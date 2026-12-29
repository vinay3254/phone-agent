use crate::error::{AgentError, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Bounds {
    pub fn parse(raw: &str) -> Option<Self> {
        // Format: [left,top][right,bottom]
        let trimmed = raw.trim();
        let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?;
        let (first, second) = inner.split_once("][")?;
        let (l, t) = first.split_once(',')?;
        let (r, b) = second.split_once(',')?;
        Some(Self {
            left: l.parse().ok()?,
            top: t.parse().ok()?,
            right: r.parse().ok()?,
            bottom: b.parse().ok()?,
        })
    }

    pub fn center(&self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }

    pub fn is_valid(&self) -> bool {
        self.right > self.left && self.bottom > self.top
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiNode {
    pub id: usize,
    pub resource_id: String,
    pub class: String,
    pub package: String,
    pub text: String,
    pub content_desc: String,
    pub clickable: bool,
    pub editable: bool,
    pub scrollable: bool,
    pub enabled: bool,
    pub focused: bool,
    pub checked: bool,
    pub bounds: Bounds,
}

impl UiNode {
    pub fn label(&self) -> &str {
        if !self.text.is_empty() {
            &self.text
        } else if !self.content_desc.is_empty() {
            &self.content_desc
        } else if !self.resource_id.is_empty() {
            self.resource_id
                .rsplit('/')
                .next()
                .unwrap_or(&self.resource_id)
        } else {
            self.short_class()
        }
    }

    pub fn short_class(&self) -> &str {
        self.class.rsplit('.').next().unwrap_or(&self.class)
    }

    pub fn is_interactive(&self) -> bool {
        self.enabled
            && self.bounds.is_valid()
            && (self.clickable
                || self.editable
                || self.scrollable
                || !self.text.is_empty()
                || !self.content_desc.is_empty())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UiTree {
    pub nodes: Vec<UiNode>,
}

impl UiTree {
    pub fn parse(xml: &str) -> Result<Self> {
        let mut reader = Reader::from_str(xml);
        reader.config_mut().trim_text(true);

        let mut nodes = Vec::new();
        let mut buf = Vec::new();

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Empty(ref e)) | Ok(Event::Start(ref e)) => {
                    if e.name().as_ref() == b"node" {
                        if let Some(node) = Self::parse_node_attrs(e, nodes.len()) {
                            nodes.push(node);
                        }
                    }
                }
                Ok(Event::Eof) => break,
                Err(e) => {
                    return Err(AgentError::UiParse(format!(
                        "XML error at {}: {}",
                        reader.error_position(),
                        e
                    )));
                }
                _ => {}
            }
            buf.clear();
        }

        Ok(Self { nodes })
    }

    fn parse_node_attrs(e: &quick_xml::events::BytesStart<'_>, id: usize) -> Option<UiNode> {
        let mut resource_id = String::new();
        let mut class = String::new();
        let mut package = String::new();
        let mut text = String::new();
        let mut content_desc = String::new();
        let mut clickable = false;
        let mut editable = false;
        let mut scrollable = false;
        let mut enabled = true;
        let mut focused = false;
        let mut checked = false;
        let mut bounds = None;

        for attr in e.attributes().flatten() {
            let key = std::str::from_utf8(attr.key.as_ref()).unwrap_or("");
            let val = attr.unescape_value().unwrap_or_default().to_string();
            match key {
                "resource-id" => resource_id = val,
                "class" => class = val,
                "package" => package = val,
                "text" => text = val,
                "content-desc" => content_desc = val,
                "clickable" => clickable = val == "true",
                "editable" => editable = val == "true",
                "scrollable" => scrollable = val == "true",
                "enabled" => enabled = val == "true",
                "focused" => focused = val == "true",
                "checked" => checked = val == "true",
                "bounds" => bounds = Bounds::parse(&val),
                _ => {}
            }
        }

        // Heuristic: EditText is editable even if attribute is omitted
        if !editable && class.contains("EditText") {
            editable = true;
        }

        let bounds = bounds?;
        Some(UiNode {
            id,
            resource_id,
            class,
            package,
            text,
            content_desc,
            clickable,
            editable,
            scrollable,
            enabled,
            focused,
            checked,
            bounds,
        })
    }

    pub fn get(&self, id: usize) -> Option<&UiNode> {
        self.nodes.get(id)
    }

    pub fn interactive_nodes(&self) -> Vec<&UiNode> {
        self.nodes.iter().filter(|n| n.is_interactive()).collect()
    }

    pub fn to_compact_prompt(&self, max_nodes: usize) -> String {
        let interactive = self.interactive_nodes();
        if interactive.is_empty() {
            return "(no interactive UI nodes detected)".to_string();
        }

        let mut lines = Vec::new();
        for node in interactive.into_iter().take(max_nodes) {
            let (cx, cy) = node.bounds.center();
            let mut flags = Vec::new();
            if node.clickable {
                flags.push("clickable");
            }
            if node.editable {
                flags.push("editable");
            }
            if node.scrollable {
                flags.push("scrollable");
            }
            if node.focused {
                flags.push("focused");
            }
            if node.checked {
                flags.push("checked");
            }

            let short_id = node
                .resource_id
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .map(|s| format!(" id={s}"))
                .unwrap_or_default();

            let desc = if !node.content_desc.is_empty() && node.content_desc != node.text {
                format!(" desc=\"{}\"", node.content_desc.replace('\n', " "))
            } else {
                String::new()
            };

            let text_part = if !node.text.is_empty() {
                format!(" \"{}\"", node.text.replace('\n', " "))
            } else {
                String::new()
            };

            lines.push(format!(
                "[{}] {}{}{}{} @({},{}) [{}]",
                node.id,
                node.short_class(),
                text_part,
                desc,
                short_id,
                cx,
                cy,
                flags.join(",")
            ));
        }
        lines.join("\n")
    }

    pub fn fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for n in self.interactive_nodes() {
            n.resource_id.hash(&mut hasher);
            n.text.hash(&mut hasher);
            n.content_desc.hash(&mut hasher);
            n.bounds.left.hash(&mut hasher);
            n.bounds.top.hash(&mut hasher);
        }
        hasher.finish()
    }
}
