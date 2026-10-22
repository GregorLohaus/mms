fn main() {
    println!("cargo:rerun-if-changed=src/ofx/varargs.c");
    cc::Build::new().file("src/ofx/varargs.c").warnings(true).compile("ofx_varargs");
}
