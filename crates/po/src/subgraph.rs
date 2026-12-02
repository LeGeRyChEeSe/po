//! ComfyUI's subgraphs, unfolded. A workflow of the interface format may hold, under
//! `definitions.subgraphs`, graphs of their own that a node of the workflow stands for (its type
//! is the subgraph's id): ComfyUI's recent templates wrap their whole chain in one. Inside, links
//! come from the virtual input node (-10) - what the instance node receives - and go to the
//! virtual output node (-20) - what it gives. Unfolded, the workflow is a plain graph again,
//! the rest of Po reads as any other. The values a subgraph shows on its node ("promoted"
//! widgets) stay in its inner nodes: an instance input without a link keeps them.

use std::collections::HashMap;

use serde_json::{Value, json};

/// A link, in the array form: id, origin, origin slot, target, target slot, type.
type Link = (i64, i64, i64, i64, i64, String);

fn link_of(value: &Value) -> Option<Link> {
    match value {
        Value::Array(a) => Some((
            a.first()?.as_i64()?,
            a.get(1)?.as_i64()?,
            a.get(2)?.as_i64()?,
            a.get(3)?.as_i64()?,
            a.get(4)?.as_i64()?,
            a.get(5).and_then(Value::as_str).unwrap_or("").to_owned(),
        )),
        Value::Object(o) => Some((
            o.get("id")?.as_i64()?,
            o.get("origin_id")?.as_i64()?,
            o.get("origin_slot")?.as_i64()?,
            o.get("target_id")?.as_i64()?,
            o.get("target_slot")?.as_i64()?,
            o.get("type").and_then(Value::as_str).unwrap_or("").to_owned(),
        )),
        _ => None,
    }
}

fn to_value(l: &Link) -> Value {
    json!([l.0, l.1, l.2, l.3, l.4, l.5])
}

/// The workflow with every subgraph unfolded (nested ones too); any other workflow as it is.
pub fn flatten(workflow: &Value) -> Value {
    let Some(defs) = workflow.pointer("/definitions/subgraphs").and_then(Value::as_array).filter(|d| !d.is_empty()) else {
        return workflow.clone();
    };
    let defs: HashMap<String, &Value> = defs.iter().filter_map(|d| Some((d.get("id")?.as_str()?.to_owned(), d))).collect();
    let mut nodes: Vec<Value> = workflow.get("nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut links: Vec<Link> = workflow.get("links").and_then(Value::as_array).into_iter().flatten().filter_map(link_of).collect();
    let mut next_node = nodes.iter().filter_map(|n| n.get("id").and_then(Value::as_i64)).max().unwrap_or(0) + 1;
    let mut next_link = links.iter().map(|l| l.0).max().unwrap_or(0) + 1;
    // Nested subgraphs unfold one level per round.
    for _ in 0..8 {
        let Some(at) = nodes.iter().position(|n| n.get("type").and_then(Value::as_str).is_some_and(|t| defs.contains_key(t))) else { break };
        let instance = nodes.remove(at);
        let def = defs[instance.get("type").and_then(Value::as_str).unwrap_or_default()];
        let instance_id = instance.get("id").and_then(Value::as_i64).unwrap_or(-1);
        let instance_mode = instance.get("mode").and_then(Value::as_i64).unwrap_or(0);
        // What feeds the instance, input by input (by the subgraph input's name).
        let feeding: HashMap<String, Link> = instance
            .get("inputs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|i| {
                let link = i.get("link").and_then(Value::as_i64)?;
                Some((i.get("name")?.as_str()?.to_owned(), links.iter().find(|l| l.0 == link)?.clone()))
            })
            .collect();
        let inputs: Vec<(String, Vec<i64>)> = def
            .get("inputs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|i| Some((i.get("name")?.as_str()?.to_owned(), i.get("linkIds").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default())))
            .collect();
        let inner_links: Vec<Link> = def.get("links").and_then(Value::as_array).into_iter().flatten().filter_map(link_of).collect();
        let mut ids: HashMap<i64, i64> = HashMap::new();
        for node in def.get("nodes").and_then(Value::as_array).into_iter().flatten() {
            if let Some(old) = node.get("id").and_then(Value::as_i64) {
                ids.insert(old, next_node);
                next_node += 1;
            }
        }
        // Inner links: renumbered; from the input node, joined to what feeds the instance (none:
        // the inner value stays); to the output node, kept to rewire what the instance feeds.
        let mut renumbered: HashMap<i64, Option<i64>> = HashMap::new();
        let mut outputs: HashMap<i64, (i64, i64)> = HashMap::new();
        for l in &inner_links {
            if l.3 == -20 {
                if let Some(origin) = ids.get(&l.1) {
                    outputs.insert(l.4, (*origin, l.2));
                } else if l.1 == -10 {
                    // Straight through: what feeds the instance input goes on.
                    let name = inputs.iter().find(|(_, linked)| linked.contains(&l.0)).map(|(n, _)| n.clone());
                    if let Some(from) = name.and_then(|n| feeding.get(&n)) {
                        outputs.insert(l.4, (from.1, from.2));
                    }
                }
                continue;
            }
            let Some(target) = ids.get(&l.3).copied() else { continue };
            let origin = if l.1 == -10 {
                let name = inputs.iter().find(|(_, linked)| linked.contains(&l.0)).map(|(n, _)| n.clone());
                name.and_then(|n| feeding.get(&n)).map(|from| (from.1, from.2))
            } else {
                ids.get(&l.1).map(|o| (*o, l.2))
            };
            match origin {
                Some((origin, slot)) => {
                    links.push((next_link, origin, slot, target, l.4, l.5.clone()));
                    renumbered.insert(l.0, Some(next_link));
                    next_link += 1;
                }
                None => {
                    renumbered.insert(l.0, None);
                }
            }
        }
        for node in def.get("nodes").and_then(Value::as_array).into_iter().flatten() {
            let mut node = node.clone();
            let Some(old) = node.get("id").and_then(Value::as_i64) else { continue };
            node["id"] = json!(ids[&old]);
            if instance_mode != 0 {
                node["mode"] = json!(instance_mode);
            }
            if let Some(list) = node.get_mut("inputs").and_then(Value::as_array_mut) {
                for input in list {
                    if let Some(link) = input.get("link").and_then(Value::as_i64) {
                        input["link"] = renumbered.get(&link).copied().flatten().map_or(Value::Null, |l| json!(l));
                    }
                }
            }
            nodes.push(node);
        }
        // What the instance fed now comes from inside; what fed it is consumed.
        links.retain(|l| l.3 != instance_id);
        for l in links.iter_mut().filter(|l| l.1 == instance_id) {
            if let Some((origin, slot)) = outputs.get(&l.2) {
                l.1 = *origin;
                l.2 = *slot;
            }
        }
        links.retain(|l| l.1 != instance_id);
    }
    let mut out = workflow.clone();
    out["nodes"] = Value::Array(nodes);
    out["links"] = Value::Array(links.iter().map(to_value).collect());
    if let Some(o) = out.as_object_mut() {
        o.remove("definitions");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A subgraph wrapping a text encoder: the instance's prompt widget stays in the inner node,
    /// the inner output feeds what the instance fed.
    #[test]
    fn a_subgraph_unfolds_into_a_plain_graph() {
        let workflow = json!({
            "nodes": [
                {"id": 1, "type": "CLIPLoader", "widgets_values": ["c.safetensors", "wan", "default"]},
                {"id": 2, "type": "sub-1", "inputs": [{"name": "clip", "type": "CLIP", "link": 10}, {"name": "text", "type": "STRING", "widget": {"name": "text"}, "link": null}]},
                {"id": 3, "type": "KSampler", "inputs": [{"name": "positive", "type": "CONDITIONING", "link": 11}]}
            ],
            "links": [[10, 1, 0, 2, 0, "CLIP"], [11, 2, 0, 3, 0, "CONDITIONING"]],
            "definitions": {"subgraphs": [{
                "id": "sub-1",
                "inputs": [{"name": "clip", "linkIds": [20]}, {"name": "text", "linkIds": [21]}],
                "nodes": [{"id": 7, "type": "CLIPTextEncode", "inputs": [{"name": "clip", "type": "CLIP", "link": 20}, {"name": "text", "type": "STRING", "widget": {"name": "text"}, "link": 21}], "widgets_values": ["inner prompt"]}],
                "links": [
                    {"id": 20, "origin_id": -10, "origin_slot": 0, "target_id": 7, "target_slot": 0, "type": "CLIP"},
                    {"id": 21, "origin_id": -10, "origin_slot": 1, "target_id": 7, "target_slot": 1, "type": "STRING"},
                    {"id": 22, "origin_id": 7, "origin_slot": 0, "target_id": -20, "target_slot": 0, "type": "CONDITIONING"}
                ]
            }]}
        });
        let flat = flatten(&workflow);
        let nodes = flat["nodes"].as_array().unwrap();
        assert!(nodes.iter().all(|n| n["type"] != "sub-1"));
        let encoder = nodes.iter().find(|n| n["type"] == "CLIPTextEncode").unwrap();
        let id = encoder["id"].as_i64().unwrap();
        assert!(encoder["inputs"][1]["link"].is_null(), "the promoted widget keeps its inner value");
        let links: Vec<Link> = flat["links"].as_array().unwrap().iter().filter_map(link_of).collect();
        assert!(links.iter().any(|l| l.1 == 1 && l.3 == id), "the loader feeds the inner encoder");
        let to_sampler = links.iter().find(|l| l.3 == 3).unwrap();
        assert_eq!((to_sampler.1, to_sampler.0), (id, 11), "the sampler is fed from inside");
        let plain = json!({"nodes": [], "links": []});
        assert_eq!(flatten(&plain), plain);
    }
}

#[cfg(test)]
mod real {
    /// `PO_TEST_WORKFLOW` (a template with subgraphs) and `PO_TEST_OBJECT_INFO` (a ComfyUI's
    /// `/object_info`): the template converts, prompt and seed in place.
    #[test]
    #[ignore]
    fn a_real_template_converts() {
        let (Ok(workflow), Ok(info)) = (std::env::var("PO_TEST_WORKFLOW"), std::env::var("PO_TEST_OBJECT_INFO")) else { return };
        let info: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(info).unwrap()).unwrap();
        crate::video::learn_widgets(&info);
        let workflow: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(workflow).unwrap()).unwrap();
        let api = crate::video::api_prompt(&workflow, "a lighthouse at dawn", None, None, "po/t", 42).unwrap();
        for (id, node) in api.as_object().unwrap() {
            eprintln!("{id} {} {}", node["class_type"], node["inputs"].to_string().chars().take(400).collect::<String>());
        }
    }
}
