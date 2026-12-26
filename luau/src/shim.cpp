// What mms needs of Luau, as functions Rust can call: checking a script against the definitions of
// what it may use, suggesting what may go where the caret is, and running it on a leash. Nothing
// thrown in here gets out.

#include "Luau/AstQuery.h"
#include "Luau/Autocomplete.h"
#include "Luau/BuiltinDefinitions.h"
#include "Luau/Compiler.h"
#include "Luau/Error.h"
#include "Luau/FileResolver.h"
#include "Luau/Frontend.h"
#include "Luau/ToString.h"
#include "Luau/TypeUtils.h"
#include "lua.h"
#include "lualib.h"

#include <algorithm>
#include <chrono>
#include <cstdlib>
#include <string>
#include <vector>

extern "C" {
/// Lines and columns from 0, columns in bytes.
typedef void (*Problem)(void* to, uint32_t line, uint32_t column, uint32_t end_line, uint32_t end_column, const char* text, size_t len);
typedef void (*Suggestion)(void* to, int kind, const char* name, size_t name_len, const char* owner, size_t owner_len, const char* type, size_t type_len);
typedef void (*Text)(void* to, const char* text, size_t len);
}

namespace {

/// What a `Suggestion` is: something there by itself, a member of what is before the caret, an option
/// of the table the caret is in, and, no suggestion itself, the type of what goes there.
enum Kind { BINDING = 0, KEYWORD = 1, MEMBER = 2, OPTION = 3, WANTED = 4 };

const char* const NAME = "script";
/// The longest a script is checked for, in seconds.
const double CHECKED_FOR = 1.0;

struct Files : Luau::FileResolver {
    std::string script;
    std::optional<Luau::SourceCode> readSource(const Luau::ModuleName& name) override {
        if (name != NAME)
            return std::nullopt;
        return Luau::SourceCode{script, Luau::SourceCode::Script};
    }
};

struct Strict : Luau::ConfigResolver {
    Luau::Config config;
    Strict() { config.mode = Luau::Mode::Strict; }
    const Luau::Config& getConfig(const Luau::ModuleName&, const Luau::TypeCheckLimits&) const override { return config; }
};

Luau::FrontendOptions options() {
    Luau::FrontendOptions o;
    o.retainFullTypeGraphs = true;
    o.moduleTimeLimitSec = CHECKED_FOR;
    return o;
}

/// The tables `type` may be that have fields by name, each with its fields.
std::vector<const Luau::TableType*> tables(Luau::TypeId type) {
    std::vector<const Luau::TableType*> found;
    type = Luau::follow(type);
    if (auto* t = Luau::get<Luau::TableType>(type)) {
        if (!t->indexer)
            found.push_back(t);
    } else if (auto* u = Luau::get<Luau::UnionType>(type)) {
        for (auto part : u)
            for (auto* t : tables(part))
                found.push_back(t);
    }
    return found;
}

std::string_view key_of(const Luau::AstExprTable::Item& item) {
    auto* key = item.key ? item.key->as<Luau::AstExprConstantString>() : nullptr;
    return key ? std::string_view(key->value.data, key->value.size) : std::string_view();
}

/// Fields given that what takes them doesn't have, which Luau lets pass as what is more is no harm:
/// here it is an option misspelt.
struct Misspelt : Luau::AstVisitor {
    const Luau::Module& module;
    void* to;
    Problem problem;
    Misspelt(const Luau::Module& module, void* to, Problem problem) : module(module), to(to), problem(problem) {}

    bool visit(Luau::AstExprTable* table) override {
        auto* wanted = module.astExpectedTypes.find(table);
        auto may = wanted ? tables(*wanted) : std::vector<const Luau::TableType*>();
        for (auto& item : may.empty() ? Luau::AstArray<Luau::AstExprTable::Item>{} : table->items) {
            std::string key(key_of(item));
            bool known = key.empty() || std::any_of(may.begin(), may.end(), [&](auto* t) { return t->props.count(key) > 0; });
            if (known)
                continue;
            std::string text = "There is no option '" + key + "' here, only ";
            size_t n = 0;
            for (auto& [name, _] : may[0]->props)
                text += (n++ ? ", " : "") + name;
            auto at = item.key->location;
            problem(to, at.begin.line, at.begin.column, at.end.line, at.end.column, text.data(), text.size());
        }
        return true;
    }
};

/// Finds the name standing in for what is to be written, and the table it is an item of, if it is.
struct Here : Luau::AstVisitor {
    std::string_view name;
    Luau::AstExpr* found = nullptr;
    Luau::AstExprTable* in = nullptr;
    explicit Here(std::string_view name) : name(name) {}
    bool visit(Luau::AstExprGlobal* e) override {
        if (name == e->name.value)
            found = e;
        return true;
    }
    bool visit(Luau::AstExprTable* table) override {
        for (auto& item : table->items) {
            auto* e = item.kind == Luau::AstExprTable::Item::Kind::List ? item.value->as<Luau::AstExprGlobal>() : nullptr;
            if (e && name == e->name.value)
                in = table;
        }
        return true;
    }
};

} // namespace

struct Checker {
    Files files;
    Strict strict;
    Luau::Frontend frontend;
    Checker() : frontend(Luau::SolverMode::New, &files, &strict, options()) {}
};

namespace {

void suggest(void* to, Suggestion suggestion, int kind, const std::string& name, const std::string& owner, const std::string& type) {
    suggestion(to, kind, name.data(), name.size(), owner.data(), owner.size(), type.data(), type.size());
}

/// Checks `script` and gives the module it makes, if it does.
Luau::ModulePtr checked(Checker* c, const char* script, size_t len, bool complete, Luau::CheckResult* result) {
    c->files.script.assign(script, len);
    c->frontend.markDirty(NAME);
    auto o = options();
    o.forAutocomplete = complete;
    auto r = c->frontend.check(NAME, o);
    if (result)
        *result = std::move(r);
    // The new solver has one for both.
    return c->frontend.moduleResolver.getModule(NAME);
}

void failed(void* to, Problem problem, const char* what) {
    std::string text = std::string("This can't be checked: ") + what;
    problem(to, 0, 0, 0, 0, text.data(), text.size());
}

} // namespace

extern "C" {

/// `without`: names of Luau's own a script doesn't get, each ended by a zero, the last by two.
Checker* luau_checker(const char* definitions, size_t len, const char* without, void* to, Problem problem) try {
    auto* c = new Checker();
    for (auto* globals : {&c->frontend.globals, &c->frontend.globalsForAutocomplete}) {
        bool complete = globals == &c->frontend.globalsForAutocomplete;
        Luau::registerBuiltinGlobals(c->frontend, *globals, complete);
        for (const char* name = without; *name; name += strlen(name) + 1)
            globals->globalScope->bindings.erase(Luau::AstName(globals->globalNames.names->getOrAdd(name)));
        auto loaded = c->frontend.loadDefinitionFile(*globals, globals->globalScope, std::string_view(definitions, len), "@mms", false, complete);
        for (auto& e : loaded.parseResult.errors) {
            auto at = e.getLocation();
            problem(to, at.begin.line, at.begin.column, at.end.line, at.end.column, e.getMessage().data(), e.getMessage().size());
        }
        if (loaded.module)
            for (auto& e : loaded.module->errors) {
                auto text = Luau::toString(e);
                problem(to, e.location.begin.line, e.location.begin.column, e.location.end.line, e.location.end.column, text.data(), text.size());
            }
        Luau::freeze(globals->globalTypes);
    }
    return c;
} catch (const std::exception& e) {
    failed(to, problem, e.what());
    return nullptr;
}

void luau_checker_free(Checker* c) { delete c; }

void luau_check(Checker* c, const char* script, size_t len, void* to, Problem problem) try {
    Luau::CheckResult result;
    auto module = checked(c, script, len, false, &result);
    for (auto& e : result.errors) {
        auto text = Luau::toString(e);
        problem(to, e.location.begin.line, e.location.begin.column, e.location.end.line, e.location.end.column, text.data(), text.size());
    }
    if (auto* source = c->frontend.getSourceModule(NAME); source && source->root && module) {
        Misspelt misspelt(*module, to, problem);
        source->root->visit(&misspelt);
    }
} catch (const std::exception& e) {
    failed(to, problem, e.what());
}

/// What may go at `line` and `column` of `script`, where the name `here` stands for what is to be
/// written.
void luau_complete(Checker* c, const char* script, size_t len, uint32_t line, uint32_t column, const char* here, void* to, Suggestion suggestion) try {
    auto module = checked(c, script, len, true, nullptr);
    auto* source = c->frontend.getSourceModule(NAME);
    if (source && source->root && module) {
        Here at(here);
        source->root->visit(&at);
        if (at.found)
            if (auto* wanted = module->astExpectedTypes.find(at.found))
                suggest(to, suggestion, WANTED, "", "", Luau::toString(*wanted));
        if (at.in)
            if (auto* wanted = module->astExpectedTypes.find(at.in))
                for (auto* table : tables(*wanted))
                    for (auto& [name, prop] : table->props) {
                        auto& items = at.in->items;
                        bool given = std::any_of(items.begin(), items.end(), [&](auto& item) { return key_of(item) == name; });
                        if (!given)
                            suggest(to, suggestion, OPTION, name, table->name.value_or(""), prop.readTy ? Luau::toString(*prop.readTy) : "");
                    }
    }
    auto result = Luau::autocomplete(c->frontend, NAME, Luau::Position{line, column}, [](auto, auto, auto) { return std::nullopt; });
    for (auto& [name, entry] : result.entryMap) {
        using Entry = Luau::AutocompleteEntryKind;
        bool property = entry.kind == Entry::Property;
        if (property && result.context != Luau::AutocompleteContext::Property)
            continue;
        if (!property && entry.kind != Entry::Binding && entry.kind != Entry::Keyword)
            continue;
        std::string owner = entry.containingExternType && *entry.containingExternType ? (*entry.containingExternType)->name : "";
        int kind = property ? MEMBER : entry.kind == Entry::Keyword ? KEYWORD : BINDING;
        suggest(to, suggestion, kind, name, owner, entry.type ? Luau::toString(*entry.type) : "");
    }
} catch (const std::exception&) {
}

// Running.

struct Leash {
    size_t used = 0, most;
    std::chrono::steady_clock::time_point until;
};

static void* within(void* ud, void* ptr, size_t before, size_t size) {
    auto* leash = static_cast<Leash*>(ud);
    if (size == 0) {
        leash->used -= before;
        free(ptr);
        return nullptr;
    }
    if (size > before && leash->used + (size - before) > leash->most)
        return nullptr;
    void* now = realloc(ptr, size);
    if (now)
        leash->used += size - before;
    return now;
}

static void in_time(lua_State* L, int gc) {
    // Not from within its collecting, which nothing may stop.
    if (gc >= 0)
        return;
    void* ud;
    lua_getallocf(L, &ud);
    if (std::chrono::steady_clock::now() > static_cast<Leash*>(ud)->until) {
        luaL_checkstack(L, 1, "it goes on too long");
        luaL_error(L, "it goes on too long");
    }
}

/// Writes a text as JSON has it, for a prelude to write what it hands over by.
static int quote(lua_State* L) {
    size_t n = 0;
    const char* text = luaL_checklstring(L, 1, &n);
    std::string out = "\"";
    for (size_t i = 0; i < n; i++) {
        unsigned char c = text[i];
        char escaped[8];
        if (c == '"' || c == '\\' || c < 32)
            out.append(escaped, snprintf(escaped, sizeof escaped, "\\u%04x", c));
        else
            out += char(c);
    }
    out += '"';
    lua_pushlstring(L, out.data(), out.size());
    return 1;
}

/// Loads and calls `source` with `args` on the stack; false with its error there where that fails.
static bool call(lua_State* L, const char* name, const char* source, size_t len, int results) {
    Luau::CompileOptions o;
    std::string code = Luau::compile(std::string(source, len), o);
    if (luau_load(L, name, code.data(), code.size(), 0) != 0)
        return false;
    return lua_pcall(L, 0, results, 0) == 0;
}

/// Runs `prelude`, which leaves the globals a script has and gives a function that writes what the
/// script returns as text; then `script`, whose text goes to `text`. What goes wrong goes to `error`.
void luau_run(const char* prelude, size_t prelude_len, const char* script, size_t len, const char* without, size_t memory, uint32_t milliseconds, void* to, Text text, Text error) try {
    Leash leash;
    leash.most = memory;
    leash.until = std::chrono::steady_clock::now() + std::chrono::milliseconds(milliseconds);
    lua_State* L = lua_newstate(within, &leash);
    if (!L)
        return error(to, "there is no memory", 18);
    struct Close {
        lua_State* L;
        ~Close() { lua_close(L); }
    } close{L};
    auto tell = [&](Text into) {
        size_t n = 0;
        const char* said = lua_tolstring(L, -1, &n);
        into(to, said ? said : "it failed", said ? n : 9);
    };
    lua_callbacks(L)->interrupt = in_time;
    const luaL_Reg libraries[] = {{"", luaopen_base}, {LUA_TABLIBNAME, luaopen_table}, {LUA_MATHLIBNAME, luaopen_math}};
    for (auto& library : libraries) {
        lua_pushcfunction(L, library.func, nullptr);
        lua_pushstring(L, library.name);
        lua_call(L, 1, 0);
    }
    lua_pushcfunction(L, quote, "quote");
    lua_setglobal(L, "mms_quote");
    if (!call(L, "=mms", prelude, prelude_len, 1))
        return tell(error);
    lua_pushnil(L);
    lua_setglobal(L, "mms_quote");
    for (const char* name = without; *name; name += strlen(name) + 1) {
        lua_pushnil(L);
        lua_setglobal(L, name);
    }
    luaL_sandbox(L);
    luaL_sandboxthread(L);
    if (!call(L, "=script", script, len, 1))
        return tell(error);
    if (lua_pcall(L, 1, 1, 0) != 0)
        return tell(error);
    tell(text);
} catch (const std::exception& e) {
    std::string what = e.what();
    error(to, what.data(), what.size());
}

}
