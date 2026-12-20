use anyhow::{Result, anyhow};

use crate::format::Format;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKey {
    Field(String),
    Index(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub enum NodeValue {
    Object(Vec<usize>),
    Array(Vec<usize>),
    String(String),
    Number(String),
    Bool(bool),
    Null,
}

impl NodeValue {
    pub fn is_container(&self) -> bool {
        matches!(self, NodeValue::Object(_) | NodeValue::Array(_))
    }

    pub fn children(&self) -> &[usize] {
        match self {
            NodeValue::Object(c) | NodeValue::Array(c) => c,
            _ => &[],
        }
    }

    pub fn collapsed_summary(&self) -> String {
        match self {
            NodeValue::Object(c) => {
                if c.len() == 1 {
                    "{1 key}".to_string()
                } else {
                    format!("{{{} keys}}", c.len())
                }
            }
            NodeValue::Array(c) => {
                if c.len() == 1 {
                    "[1 item]".to_string()
                } else {
                    format!("[{} items]", c.len())
                }
            }
            _ => String::new(),
        }
    }

    pub fn scalar_search_text(&self) -> Option<&str> {
        match self {
            NodeValue::String(s) | NodeValue::Number(s) => Some(s.as_str()),
            NodeValue::Bool(true) => Some("true"),
            NodeValue::Bool(false) => Some("false"),
            NodeValue::Null => Some("null"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TreeNode {
    pub id: usize,
    pub parent: Option<usize>,
    pub depth: usize,
    pub key: Option<NodeKey>,
    pub value: NodeValue,
}

#[derive(Debug, Clone)]
pub struct TreeData {
    pub nodes: Vec<TreeNode>,
    pub root: usize,
}

impl TreeData {
    pub fn parse(content: &str, format: Format) -> Result<Self> {
        let mut nodes = Vec::new();
        let root = match format {
            Format::Json => {
                let val: serde_json::Value = serde_json::from_str(content)
                    .map_err(|e| anyhow!("JSON parse error: {e}"))?;
                insert_json(&mut nodes, None, 0, None, &val)
            }
            Format::Jsonl => {
                let mut records = Vec::new();
                for (line_no, raw_line) in content.lines().enumerate() {
                    let trimmed = raw_line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let val: serde_json::Value = serde_json::from_str(trimmed)
                        .map_err(|e| anyhow!("JSONL parse error on line {}: {e}", line_no + 1))?;
                    records.push(val);
                }
                let arr = serde_json::Value::Array(records);
                insert_json(&mut nodes, None, 0, None, &arr)
            }
            Format::Yaml => {
                use serde::Deserialize;
                let mut docs: Vec<serde_yaml_ng::Value> = Vec::new();
                for doc in serde_yaml_ng::Deserializer::from_str(content) {
                    let val = serde_yaml_ng::Value::deserialize(doc)
                        .map_err(|e| anyhow!("YAML parse error: {e}"))?;
                    docs.push(val);
                }
                match docs.len() {
                    0 => insert_yaml(&mut nodes, None, 0, None, &serde_yaml_ng::Value::Null),
                    1 => insert_yaml(&mut nodes, None, 0, None, &docs[0]),
                    _ => insert_yaml(
                        &mut nodes,
                        None,
                        0,
                        None,
                        &serde_yaml_ng::Value::Sequence(docs),
                    ),
                }
            }
            Format::Toml => {
                let val: toml::Value = toml::from_str(content)
                    .map_err(|e| anyhow!("TOML parse error: {e}"))?;
                insert_toml(&mut nodes, None, 0, None, &val)
            }
            _ => {
                // Fallback attempt: JSON -> YAML -> TOML
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(content) {
                    insert_json(&mut nodes, None, 0, None, &val)
                } else if let Ok(val) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(content) {
                    insert_yaml(&mut nodes, None, 0, None, &val)
                } else if let Ok(val) = toml::from_str::<toml::Value>(content) {
                    insert_toml(&mut nodes, None, 0, None, &val)
                } else {
                    return Err(anyhow!("Could not parse structured data"));
                }
            }
        };
        Ok(Self { nodes, root })
    }

    pub fn node(&self, id: usize) -> &TreeNode {
        &self.nodes[id]
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

fn push_node(
    nodes: &mut Vec<TreeNode>,
    parent: Option<usize>,
    depth: usize,
    key: Option<NodeKey>,
    value: NodeValue,
) -> usize {
    let id = nodes.len();
    nodes.push(TreeNode {
        id,
        parent,
        depth,
        key,
        value,
    });
    id
}

fn insert_json(
    nodes: &mut Vec<TreeNode>,
    parent: Option<usize>,
    depth: usize,
    key: Option<NodeKey>,
    val: &serde_json::Value,
) -> usize {
    match val {
        serde_json::Value::Null => push_node(nodes, parent, depth, key, NodeValue::Null),
        serde_json::Value::Bool(b) => push_node(nodes, parent, depth, key, NodeValue::Bool(*b)),
        serde_json::Value::Number(n) => {
            push_node(nodes, parent, depth, key, NodeValue::Number(n.to_string()))
        }
        serde_json::Value::String(s) => {
            push_node(nodes, parent, depth, key, NodeValue::String(s.clone()))
        }
        serde_json::Value::Array(items) => {
            let id = push_node(nodes, parent, depth, key, NodeValue::Array(Vec::new()));
            let mut children = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                let cid = insert_json(nodes, Some(id), depth + 1, Some(NodeKey::Index(i)), item);
                children.push(cid);
            }
            nodes[id].value = NodeValue::Array(children);
            id
        }
        serde_json::Value::Object(map) => {
            let id = push_node(nodes, parent, depth, key, NodeValue::Object(Vec::new()));
            let mut children = Vec::with_capacity(map.len());
            for (k, v) in map {
                let cid = insert_json(
                    nodes,
                    Some(id),
                    depth + 1,
                    Some(NodeKey::Field(k.clone())),
                    v,
                );
                children.push(cid);
            }
            nodes[id].value = NodeValue::Object(children);
            id
        }
    }
}

fn yaml_key_to_string(k: &serde_yaml_ng::Value) -> String {
    match k {
        serde_yaml_ng::Value::String(s) => s.clone(),
        serde_yaml_ng::Value::Number(n) => n.to_string(),
        serde_yaml_ng::Value::Bool(b) => b.to_string(),
        serde_yaml_ng::Value::Null => "null".to_string(),
        other => format!("{other:?}"),
    }
}

fn insert_yaml(
    nodes: &mut Vec<TreeNode>,
    parent: Option<usize>,
    depth: usize,
    key: Option<NodeKey>,
    val: &serde_yaml_ng::Value,
) -> usize {
    match val {
        serde_yaml_ng::Value::Null => push_node(nodes, parent, depth, key, NodeValue::Null),
        serde_yaml_ng::Value::Bool(b) => push_node(nodes, parent, depth, key, NodeValue::Bool(*b)),
        serde_yaml_ng::Value::Number(n) => {
            push_node(nodes, parent, depth, key, NodeValue::Number(n.to_string()))
        }
        serde_yaml_ng::Value::String(s) => {
            push_node(nodes, parent, depth, key, NodeValue::String(s.clone()))
        }
        serde_yaml_ng::Value::Sequence(items) => {
            let id = push_node(nodes, parent, depth, key, NodeValue::Array(Vec::new()));
            let mut children = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                let cid = insert_yaml(nodes, Some(id), depth + 1, Some(NodeKey::Index(i)), item);
                children.push(cid);
            }
            nodes[id].value = NodeValue::Array(children);
            id
        }
        serde_yaml_ng::Value::Mapping(map) => {
            let id = push_node(nodes, parent, depth, key, NodeValue::Object(Vec::new()));
            let mut children = Vec::with_capacity(map.len());
            for (k, v) in map {
                let kstr = yaml_key_to_string(k);
                let cid = insert_yaml(
                    nodes,
                    Some(id),
                    depth + 1,
                    Some(NodeKey::Field(kstr)),
                    v,
                );
                children.push(cid);
            }
            nodes[id].value = NodeValue::Object(children);
            id
        }
        serde_yaml_ng::Value::Tagged(tagged) => {
            insert_yaml(nodes, parent, depth, key, &tagged.value)
        }
    }
}

fn insert_toml(
    nodes: &mut Vec<TreeNode>,
    parent: Option<usize>,
    depth: usize,
    key: Option<NodeKey>,
    val: &toml::Value,
) -> usize {
    match val {
        toml::Value::String(s) => push_node(nodes, parent, depth, key, NodeValue::String(s.clone())),
        toml::Value::Integer(i) => {
            push_node(nodes, parent, depth, key, NodeValue::Number(i.to_string()))
        }
        toml::Value::Float(f) => {
            push_node(nodes, parent, depth, key, NodeValue::Number(f.to_string()))
        }
        toml::Value::Boolean(b) => push_node(nodes, parent, depth, key, NodeValue::Bool(*b)),
        toml::Value::Datetime(dt) => {
            push_node(nodes, parent, depth, key, NodeValue::String(dt.to_string()))
        }
        toml::Value::Array(items) => {
            let id = push_node(nodes, parent, depth, key, NodeValue::Array(Vec::new()));
            let mut children = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                let cid = insert_toml(nodes, Some(id), depth + 1, Some(NodeKey::Index(i)), item);
                children.push(cid);
            }
            nodes[id].value = NodeValue::Array(children);
            id
        }
        toml::Value::Table(map) => {
            let id = push_node(nodes, parent, depth, key, NodeValue::Object(Vec::new()));
            let mut children = Vec::with_capacity(map.len());
            for (k, v) in map {
                let cid = insert_toml(
                    nodes,
                    Some(id),
                    depth + 1,
                    Some(NodeKey::Field(k.clone())),
                    v,
                );
                children.push(cid);
            }
            nodes[id].value = NodeValue::Object(children);
            id
        }
    }
}
