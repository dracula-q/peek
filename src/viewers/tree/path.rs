use super::model::{NodeKey, NodeValue, TreeData};

/// Build canonical JSONPath expression for any node in the tree, e.g. `$.services.api.ports[0]`.
pub fn format_jsonpath(tree: &TreeData, node_id: usize) -> String {
    let mut segments: Vec<NodeKey> = Vec::new();
    let mut cur = Some(node_id);
    while let Some(id) = cur {
        let node = tree.node(id);
        if let Some(k) = &node.key {
            segments.push(k.clone());
        }
        cur = node.parent;
    }
    segments.reverse();

    let mut path = String::from("$");
    for seg in segments {
        match seg {
            NodeKey::Index(i) => {
                path.push_str(&format!("[{i}]"));
            }
            NodeKey::Field(name) => {
                if is_simple_identifier(&name) {
                    path.push('.');
                    path.push_str(&name);
                } else {
                    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
                    path.push_str(&format!("[\"{escaped}\"]"));
                }
            }
        }
    }
    path
}

fn is_simple_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// Convert any node/subtree back into `serde_json::Value` for clean pretty-printed copying.
pub fn subtree_to_json(tree: &TreeData, node_id: usize) -> serde_json::Value {
    let node = tree.node(node_id);
    match &node.value {
        NodeValue::Null => serde_json::Value::Null,
        NodeValue::Bool(b) => serde_json::Value::Bool(*b),
        NodeValue::String(s) => serde_json::Value::String(s.clone()),
        NodeValue::Number(n) => {
            if let Ok(i) = n.parse::<i64>() {
                serde_json::Value::Number(i.into())
            } else if let Ok(u) = n.parse::<u64>() {
                serde_json::Value::Number(u.into())
            } else if let Ok(f) = n.parse::<f64>()
                && let Some(num) = serde_json::Number::from_f64(f)
            {
                serde_json::Value::Number(num)
            } else {
                serde_json::Value::String(n.clone())
            }
        }
        NodeValue::Array(children) => serde_json::Value::Array(
            children
                .iter()
                .map(|&cid| subtree_to_json(tree, cid))
                .collect(),
        ),
        NodeValue::Object(children) => {
            let mut map = serde_json::Map::new();
            for &cid in children {
                let key = match &tree.node(cid).key {
                    Some(NodeKey::Field(k)) => k.clone(),
                    Some(NodeKey::Index(i)) => i.to_string(),
                    None => String::new(),
                };
                map.insert(key, subtree_to_json(tree, cid));
            }
            serde_json::Value::Object(map)
        }
    }
}

pub fn format_subtree_for_copy(tree: &TreeData, node_id: usize) -> String {
    let node = tree.node(node_id);
    match &node.value {
        NodeValue::String(s) => s.clone(),
        NodeValue::Number(n) => n.clone(),
        NodeValue::Bool(b) => b.to_string(),
        NodeValue::Null => "null".to_string(),
        _ => {
            let val = subtree_to_json(tree, node_id);
            serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string())
        }
    }
}
