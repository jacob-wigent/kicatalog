//! Lossless S-expression reader and writer for KiCad files.
//!
//! Every node remembers the exact whitespace that preceded it in the source, and every
//! atom keeps its raw token text. Writing an unmodified [`Document`] therefore reproduces
//! the input byte for byte (including CRLF line endings), and an edit only changes the
//! text of the nodes it touches. Newly inserted nodes are laid out the way KiCad 10 writes
//! files: one list per line, tab indentation, atom-only lists kept on one line.

use std::borrow::Cow;
use std::fmt;

mod parse;
pub use parse::ParseError;

/// A parsed file: one root list plus the whitespace around it.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub root: List,
    leading: String,
    trailing: String,
}

/// A child of a list together with the whitespace that precedes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub pre: String,
    pub node: Node,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    List(List),
    Atom(Atom),
}

/// A parenthesised list. `close_pre` is the whitespace before the closing paren.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct List {
    pub items: Vec<Item>,
    pub close_pre: String,
}

/// An atom, stored exactly as written (quoted strings keep their quotes and escapes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Atom {
    raw: String,
}

/// How a newly inserted list is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// KiCad's multi-line style: sublists on their own lines, closing paren on its own line.
    Pretty,
    /// Everything on one line, as in library tables.
    Inline,
}

impl Document {
    pub fn parse(src: &str) -> Result<Document, ParseError> {
        parse::parse(src)
    }

    pub fn new(root: List) -> Document {
        let mut root = root;
        root.layout("", "\n", Layout::Pretty);
        Document { root, leading: String::new(), trailing: "\n".into() }
    }

    /// The line ending used by this document ("\r\n" if the source used CRLF).
    pub fn newline(&self) -> &'static str {
        let crlf = |s: &str| s.contains("\r\n");
        if crlf(&self.trailing) || crlf(&self.root.close_pre) || self.root.items.iter().any(|i| crlf(&i.pre)) {
            "\r\n"
        } else {
            "\n"
        }
    }

    pub fn write(&self) -> String {
        let mut out = String::with_capacity(4096);
        out.push_str(&self.leading);
        self.root.write_to(&mut out);
        out.push_str(&self.trailing);
        out
    }
}

impl fmt::Display for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.write())
    }
}

impl Atom {
    /// A bare symbol such as `hide` or `yes`. Panics on characters that need quoting.
    pub fn symbol(s: &str) -> Atom {
        assert!(
            !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c == '(' || c == ')' || c == '"'),
            "invalid bare atom {s:?}"
        );
        Atom { raw: s.to_string() }
    }

    /// A quoted string, escaped the way KiCad escapes it.
    pub fn string(s: &str) -> Atom {
        let mut raw = String::with_capacity(s.len() + 2);
        raw.push('"');
        for c in s.chars() {
            match c {
                '"' => raw.push_str("\\\""),
                '\\' => raw.push_str("\\\\"),
                '\n' => raw.push_str("\\n"),
                '\r' => raw.push_str("\\r"),
                '\t' => raw.push_str("\\t"),
                c => raw.push(c),
            }
        }
        raw.push('"');
        Atom { raw }
    }

    /// A number formatted like KiCad: no trailing zeros, no exponent.
    pub fn number(v: f64) -> Atom {
        let mut s = format!("{v:.6}");
        if s.contains('.') {
            while s.ends_with('0') {
                s.pop();
            }
            if s.ends_with('.') {
                s.pop();
            }
        }
        if s == "-0" {
            s = "0".into();
        }
        Atom { raw: s }
    }

    pub(crate) fn from_raw(raw: String) -> Atom {
        Atom { raw }
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    pub fn is_quoted(&self) -> bool {
        self.raw.starts_with('"')
    }

    /// The atom's value with quotes removed and escapes resolved.
    pub fn value(&self) -> Cow<'_, str> {
        if !self.is_quoted() {
            return Cow::Borrowed(&self.raw);
        }
        let inner = &self.raw[1..self.raw.len() - 1];
        if !inner.contains('\\') {
            return Cow::Borrowed(inner);
        }
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        }
        Cow::Owned(out)
    }

    pub fn as_f64(&self) -> Option<f64> {
        if self.is_quoted() { None } else { self.raw.parse().ok() }
    }
}

impl Node {
    pub fn as_list(&self) -> Option<&List> {
        match self {
            Node::List(l) => Some(l),
            Node::Atom(_) => None,
        }
    }
    pub fn as_list_mut(&mut self) -> Option<&mut List> {
        match self {
            Node::List(l) => Some(l),
            Node::Atom(_) => None,
        }
    }
    pub fn as_atom(&self) -> Option<&Atom> {
        match self {
            Node::Atom(a) => Some(a),
            Node::List(_) => None,
        }
    }
    fn write_to(&self, out: &mut String) {
        match self {
            Node::List(l) => l.write_to(out),
            Node::Atom(a) => out.push_str(&a.raw),
        }
    }
}

/// Builder: `list!["property", Atom::string("Value"), ...]` style construction helpers.
impl List {
    /// A new list whose first element is the bare symbol `head`.
    pub fn new(head: &str) -> List {
        let mut l = List::default();
        l.items.push(Item { pre: String::new(), node: Node::Atom(Atom::symbol(head)) });
        l
    }

    /// Append an atom (builder style, before the list is inserted anywhere).
    pub fn with_atom(mut self, a: Atom) -> List {
        self.items.push(Item { pre: String::new(), node: Node::Atom(a) });
        self
    }

    /// Append a child list (builder style, before the list is inserted anywhere).
    pub fn with_list(mut self, l: List) -> List {
        self.items.push(Item { pre: String::new(), node: Node::List(l) });
        self
    }

    /// The value of the first atom, e.g. `property` for `(property "Value" "10k")`.
    pub fn head(&self) -> Option<&str> {
        match &self.items.first()?.node {
            Node::Atom(a) if !a.is_quoted() => Some(&a.raw),
            _ => None,
        }
    }

    /// The `i`-th element if it is an atom (index 0 is the head).
    pub fn atom(&self, i: usize) -> Option<&Atom> {
        self.items.get(i)?.node.as_atom()
    }

    /// The value of the `i`-th atom (index 0 is the head).
    pub fn value(&self, i: usize) -> Option<Cow<'_, str>> {
        self.atom(i).map(Atom::value)
    }

    /// Replace the `i`-th element with an atom, keeping its preceding whitespace.
    pub fn set_atom(&mut self, i: usize, a: Atom) {
        self.items[i].node = Node::Atom(a);
    }

    pub fn lists(&self) -> impl Iterator<Item = &List> {
        self.items.iter().filter_map(|i| i.node.as_list())
    }

    pub fn lists_mut(&mut self) -> impl Iterator<Item = &mut List> {
        self.items.iter_mut().filter_map(|i| i.node.as_list_mut())
    }

    /// First child list with the given head.
    pub fn find(&self, head: &str) -> Option<&List> {
        self.lists().find(|l| l.head() == Some(head))
    }

    pub fn find_mut(&mut self, head: &str) -> Option<&mut List> {
        self.lists_mut().find(|l| l.head() == Some(head))
    }

    pub fn find_all<'a>(&'a self, head: &'a str) -> impl Iterator<Item = &'a List> + 'a {
        self.lists().filter(move |l| l.head() == Some(head))
    }

    /// Index (into `items`) of the first child list with the given head.
    pub fn position(&self, head: &str) -> Option<usize> {
        self.items.iter().position(|i| i.node.as_list().is_some_and(|l| l.head() == Some(head)))
    }

    /// First child list whose head is `head` and whose second element has value `key`,
    /// e.g. `find_keyed("property", "Value")`.
    pub fn find_keyed(&self, head: &str, key: &str) -> Option<&List> {
        self.lists().find(|l| l.head() == Some(head) && l.value(1).as_deref() == Some(key))
    }

    pub fn find_keyed_mut(&mut self, head: &str, key: &str) -> Option<&mut List> {
        self.lists_mut().find(|l| l.head() == Some(head) && l.value(1).as_deref() == Some(key))
    }

    /// Remove and return the element at `index` together with its preceding whitespace.
    pub fn remove(&mut self, index: usize) -> Item {
        self.items.remove(index)
    }

    /// Insert a list at `index` (into `items`), laying it out to match its new siblings.
    /// Lists that came from a parsed file keep their own internal whitespace.
    pub fn insert_list(&mut self, index: usize, mut child: List, layout: Layout) {
        let nl = if self.uses_crlf() { "\r\n" } else { "\n" };
        let pre = self.child_pre(index);
        let indent = indent_of(&pre).to_string();
        if child.is_fresh() {
            child.layout(&indent, nl, layout);
        }
        self.items.insert(index, Item { pre, node: Node::List(child) });
    }

    /// Append a list as the last child (see [`List::insert_list`]).
    pub fn push_list(&mut self, child: List, layout: Layout) {
        self.insert_list(self.items.len(), child, layout);
    }

    /// Append an atom separated by one space.
    pub fn push_atom(&mut self, a: Atom) {
        self.items.push(Item { pre: " ".into(), node: Node::Atom(a) });
    }

    fn uses_crlf(&self) -> bool {
        self.close_pre.contains("\r\n") || self.items.iter().any(|i| i.pre.contains("\r\n"))
    }

    /// Whitespace for a new child at `index`: copy a neighbouring list's, else derive it.
    fn child_pre(&self, index: usize) -> String {
        let neighbour = self.items[..index.min(self.items.len())]
            .iter()
            .rev()
            .chain(self.items[index.min(self.items.len())..].iter())
            .find(|i| matches!(i.node, Node::List(_)) && !i.pre.is_empty());
        if let Some(n) = neighbour {
            return n.pre.clone();
        }
        // No sibling list: one level deeper than the closing paren, or a space if inline.
        if self.close_pre.contains('\n') { format!("{}\t", self.close_pre) } else { " ".into() }
    }

    /// True if this list was built in code and has never been laid out.
    fn is_fresh(&self) -> bool {
        self.close_pre.is_empty() && self.items.iter().skip(1).all(|i| i.pre.is_empty())
    }

    /// Assign whitespace to a freshly built list whose opening paren is at `indent`.
    /// `indent` includes the leading newline (e.g. "\n\t\t"), or is "" for the root.
    fn layout(&mut self, indent: &str, nl: &str, layout: Layout) {
        let base = indent.trim_start_matches(['\r', '\n']);
        let inner = format!("{nl}{base}\t");
        let has_lists = self.items.iter().any(|i| matches!(i.node, Node::List(_)));
        let multiline = layout == Layout::Pretty && has_lists;
        for (i, item) in self.items.iter_mut().enumerate() {
            match &mut item.node {
                Node::Atom(_) => item.pre = if i == 0 { String::new() } else { " ".into() },
                Node::List(l) => {
                    item.pre = if multiline { inner.clone() } else { " ".into() };
                    if l.is_fresh() {
                        l.layout(&inner, nl, layout);
                    }
                }
            }
        }
        // KiCad keeps the atoms that precede the first sublist on the opening line, so
        // `(property "Value" "10k"` stays together; only sublists move to new lines.
        self.close_pre = if multiline { format!("{nl}{base}") } else { String::new() };
    }

    fn write_to(&self, out: &mut String) {
        out.push('(');
        for item in &self.items {
            out.push_str(&item.pre);
            item.node.write_to(out);
        }
        out.push_str(&self.close_pre);
        out.push(')');
    }
}

/// The indentation part of a `pre` string ("\n\t\t" -> "\n\t\t", " " -> "").
fn indent_of(pre: &str) -> &str {
    match pre.rfind('\n') {
        Some(_) => pre,
        None => "",
    }
}

#[cfg(test)]
mod tests;
