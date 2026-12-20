use std::str::FromStr;

use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, Event};
use quick_xml::{Reader, Writer, XmlVersion};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    #[serde(deserialize_with = "children_within_depth")]
    pub children: Vec<Element>,
}

/// How deep an element sent from another computer may nest: a project takes ten levels or so, and
/// one nested without end would run out of stack.
const DEPTH: usize = 64;

fn children_within_depth<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<Element>, D::Error> {
    thread_local! {
        static AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    let depth = AT.get();
    if depth >= DEPTH {
        return Err(serde::de::Error::custom("elements nested too deep"));
    }
    AT.set(depth + 1);
    let children = serde::Deserialize::deserialize(from);
    AT.set(depth);
    children
}

impl Element {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn attr(mut self, key: &str, value: impl ToString) -> Self {
        self.attrs.push((key.into(), value.to_string()));
        self
    }

    pub fn attr_opt(self, key: &str, value: Option<impl ToString>) -> Self {
        match value {
            Some(v) => self.attr(key, v),
            None => self,
        }
    }

    pub fn child(mut self, child: Element) -> Self {
        self.children.push(child);
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = Element>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn req(&self, key: &str) -> Result<&str, String> {
        self.get(key)
            .ok_or_else(|| format!("<{}> is missing \"{key}\"", self.name))
    }

    pub fn parse<T: FromStr>(&self, key: &str) -> Result<T, String> {
        let raw = self.req(key)?;
        // Rust also reads "NaN" and "inf", which are no place or size for anything.
        let endless = raw.trim_start_matches(['+', '-']).starts_with(['n', 'N', 'i', 'I']);
        raw.parse()
            .ok()
            .filter(|_| !endless)
            .ok_or_else(|| format!("<{}> has an invalid \"{key}\": {raw}", self.name))
    }

    pub fn parse_or<T: FromStr>(&self, key: &str, default: T) -> Result<T, String> {
        match self.get(key) {
            Some(_) => self.parse(key),
            None => Ok(default),
        }
    }

    pub fn find(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| c.name == name)
    }

    pub fn nested<'a>(&'a self, wrapper: &'a str, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.find(wrapper).into_iter().flat_map(move |w| w.all(name))
    }

    fn write(&self, writer: &mut Writer<Vec<u8>>) -> std::io::Result<()> {
        let mut start = BytesStart::new(self.name.as_str());
        for (k, v) in &self.attrs {
            start.push_attribute(quick_xml::events::attributes::Attribute {
                key: quick_xml::name::QName(k.as_bytes()),
                value: std::borrow::Cow::Owned(escape_attribute(v).into_bytes()),
            });
        }
        if self.children.is_empty() {
            writer.write_event(Event::Empty(start))?;
        } else {
            writer.write_event(Event::Start(start))?;
            for child in &self.children {
                child.write(writer)?;
            }
            writer.write_event(Event::End(BytesEnd::new(self.name.as_str())))?;
        }
        Ok(())
    }

    pub fn to_xml(&self) -> Vec<u8> {
        let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
        writer
            .write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))
            .and_then(|_| self.write(&mut writer))
            .expect("writing to memory cannot fail");
        let mut bytes = writer.into_inner();
        bytes.push(b'\n');
        bytes
    }

    fn from_start(start: &BytesStart) -> Result<Self, String> {
        let name = String::from_utf8_lossy(start.name().as_ref()).into_owned();
        let mut attrs = Vec::new();
        for attr in start.attributes() {
            let attr = attr.map_err(|e| e.to_string())?;
            let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
            let value = attr
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|e| e.to_string())?
                .into_owned();
            attrs.push((key, value));
        }
        Ok(Self {
            name,
            attrs,
            children: Vec::new(),
        })
    }

    pub fn from_xml(text: &str) -> Result<Self, String> {
        let mut reader = Reader::from_str(text);
        reader.config_mut().trim_text(true);
        let mut stack: Vec<Element> = Vec::new();
        loop {
            match reader.read_event().map_err(|e| format!("XML error: {e}"))? {
                Event::Start(start) => stack.push(Self::from_start(&start)?),
                Event::Empty(start) => {
                    let element = Self::from_start(&start)?;
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(element),
                        None => return Ok(element),
                    }
                }
                Event::End(_) => {
                    let element = stack.pop().ok_or("Unbalanced XML")?;
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(element),
                        None => return Ok(element),
                    }
                }
                Event::Eof => return Err("Unexpected end of XML".into()),
                _ => {}
            }
        }
    }
}

fn escape_attribute(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            // XML can't hold these at all: a file with one would not open again.
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_text_is_read_back_and_no_number_is_endless() {
        let el = Element::new("clip").attr("name", "a\u{1}b <\"&'>\n\tc").attr("start", "NaN").attr("length", "-inf").attr("offset", "1.5");
        let back = Element::from_xml(&String::from_utf8(el.to_xml()).unwrap()).unwrap();
        assert_eq!(back.get("name"), Some("ab <\"&'>\n\tc"));
        assert!(back.parse::<f64>("start").is_err() && back.parse::<f64>("length").is_err());
        assert_eq!(back.parse::<f64>("offset"), Ok(1.5));
    }

    #[test]
    fn nothing_nested_without_end_comes_in() {
        let nested = |n: usize| (0..n).fold(Element::new("in"), |el, _| Element::new("out").child(el));
        let sent = |el: &Element| bincode::deserialize::<Element>(&bincode::serialize(el).unwrap());
        assert_eq!(sent(&nested(20)).unwrap(), nested(20));
        assert!(sent(&nested(200)).is_err());
        assert_eq!(sent(&nested(20)).unwrap(), nested(20), "one refused doesn't count against the next");
    }
}
