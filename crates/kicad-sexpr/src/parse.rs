use crate::{Atom, Document, Item, List, Node};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("{msg} at line {line}, column {col}")]
pub struct ParseError {
    pub msg: &'static str,
    pub line: usize,
    pub col: usize,
}

pub(crate) fn parse(src: &str) -> Result<Document, ParseError> {
    let bytes = src.as_bytes();
    let err = |msg, pos: usize| {
        let before = &src[..pos];
        let line = before.matches('\n').count() + 1;
        let col = pos - before.rfind('\n').map_or(0, |p| p + 1) + 1;
        ParseError { msg, line, col }
    };
    let ws_end = |mut i: usize| {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        i
    };

    let mut pos = ws_end(0);
    let leading = src[..pos].to_string();
    if pos >= bytes.len() || bytes[pos] != b'(' {
        return Err(err("expected '(' at start of document", pos));
    }
    pos += 1;

    // Stack of open lists; whitespace seen since the last token is attached to the next one.
    let mut stack: Vec<(List, String)> = vec![(List::default(), String::new())];
    let root = loop {
        let start = pos;
        pos = ws_end(pos);
        let pre = src[start..pos].to_string();
        if pos >= bytes.len() {
            return Err(err("unexpected end of file (unclosed list)", pos));
        }
        match bytes[pos] {
            b'(' => {
                pos += 1;
                stack.push((List::default(), pre));
            }
            b')' => {
                pos += 1;
                let (mut list, list_pre) = stack.pop().expect("stack never empty here");
                list.close_pre = pre;
                match stack.last_mut() {
                    Some((parent, _)) => parent.items.push(Item { pre: list_pre, node: Node::List(list) }),
                    None => break list,
                }
            }
            b'"' => {
                let tok_start = pos;
                pos += 1;
                loop {
                    match bytes.get(pos) {
                        None => return Err(err("unterminated string", tok_start)),
                        Some(b'\\') => pos += 2,
                        Some(b'"') => {
                            pos += 1;
                            break;
                        }
                        Some(_) => pos += 1,
                    }
                }
                if pos > bytes.len() {
                    return Err(err("unterminated string", tok_start));
                }
                push_atom(&mut stack, pre, &src[tok_start..pos]);
            }
            _ => {
                let tok_start = pos;
                while pos < bytes.len() && !matches!(bytes[pos], b' ' | b'\t' | b'\r' | b'\n' | b'(' | b')' | b'"') {
                    pos += 1;
                }
                push_atom(&mut stack, pre, &src[tok_start..pos]);
            }
        }
    };
    let rest = &src[pos..];
    if !rest.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) {
        return Err(err("unexpected content after the root list", pos + (rest.len() - rest.trim_start().len())));
    }
    Ok(Document { root, leading, trailing: rest.to_string() })
}

fn push_atom(stack: &mut [(List, String)], pre: String, raw: &str) {
    let (list, _) = stack.last_mut().expect("stack never empty here");
    list.items.push(Item { pre, node: Node::Atom(Atom::from_raw(raw.to_string())) });
}
