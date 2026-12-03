//! Whether a model file can take another's place in a workflow: the same architecture, read from
//! the files' headers - never their names, which say little (an image editing model and a video
//! model both sit in `diffusion_models`). A safetensors file: its tensors' names and shapes (the
//! scales of an fp8 file left out, so fp8 and fp16 of one model match); a LoRA: the layers it
//! touches (its rank may differ); a GGUF file: its architecture and its tensors' count.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Read once per file, as long as it does not change.
type Signatures = HashMap<(PathBuf, u64), Option<u64>>;
static CACHE: Mutex<Option<Signatures>> = Mutex::new(None);

/// The architecture's signature of a model file, `None` when it cannot be read.
pub fn signature(path: &Path, lora: bool) -> Option<u64> {
    let size = std::fs::metadata(path).ok()?.len();
    let key = (path.to_path_buf(), size ^ if lora { 1 << 63 } else { 0 });
    if let Some(known) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(&key) {
        return *known;
    }
    let lower = path.to_string_lossy().to_lowercase();
    let found = if lower.ends_with(".gguf") { gguf(path) } else if lower.ends_with(".safetensors") || lower.ends_with(".sft") { safetensors(path, lora) } else { None };
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, found);
    found
}

fn digest(parts: &[String]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

fn safetensors(path: &Path, lora: bool) -> Option<u64> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut len = [0u8; 8];
    file.read_exact(&mut len).ok()?;
    let len = u64::from_le_bytes(len);
    if len == 0 || len > 100 * 1024 * 1024 {
        return None;
    }
    let mut header = vec![0u8; len as usize];
    file.read_exact(&mut header).ok()?;
    let header: serde_json::Value = serde_json::from_slice(&header).ok()?;
    let mut parts: Vec<String> = header
        .as_object()?
        .iter()
        .filter(|(name, _)| *name != "__metadata__")
        // An fp8 file's scales: not the architecture.
        .filter(|(name, _)| !name.ends_with("scale_weight") && !name.ends_with("scale_input") && !name.contains("comfy_quant") && !name.ends_with(".weight_scale") && *name != "scaled_fp8")
        .map(|(name, info)| {
            if lora {
                // A LoRA: the layer it touches, without its rank.
                name.split(".lora_").next().unwrap_or(name).split(".alpha").next().unwrap_or(name).to_owned()
            } else {
                format!("{name}:{}", info.get("shape").map(|s| s.to_string()).unwrap_or_default())
            }
        })
        .collect();
    parts.sort();
    parts.dedup();
    (!parts.is_empty()).then(|| digest(&parts))
}

/// GGUF: its tensors' count, and its architecture when the header says it.
fn gguf(path: &Path) -> Option<u64> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 24];
    file.read_exact(&mut head).ok()?;
    if &head[0..4] != b"GGUF" {
        return None;
    }
    let tensors = u64::from_le_bytes(head[8..16].try_into().ok()?);
    let pairs = u64::from_le_bytes(head[16..24].try_into().ok()?);
    let mut architecture = String::new();
    // The key-value pairs, read until the architecture (it comes first in practice).
    for _ in 0..pairs.min(64) {
        let key = read_string(&mut file)?;
        let kind = read_u32(&mut file)?;
        if key == "general.architecture" && kind == 8 {
            architecture = read_string(&mut file)?;
            break;
        }
        skip_value(&mut file, kind)?;
    }
    Some(digest(&[architecture, tensors.to_string()]))
}

fn read_u32(file: &mut std::fs::File) -> Option<u32> {
    let mut b = [0u8; 4];
    file.read_exact(&mut b).ok()?;
    Some(u32::from_le_bytes(b))
}

fn read_u64(file: &mut std::fs::File) -> Option<u64> {
    let mut b = [0u8; 8];
    file.read_exact(&mut b).ok()?;
    Some(u64::from_le_bytes(b))
}

fn read_string(file: &mut std::fs::File) -> Option<String> {
    let len = read_u64(file)?;
    if len > 1 << 20 {
        return None;
    }
    let mut b = vec![0u8; len as usize];
    file.read_exact(&mut b).ok()?;
    String::from_utf8(b).ok()
}

/// Skips a value of GGUF type `kind`.
fn skip_value(file: &mut std::fs::File, kind: u32) -> Option<()> {
    let fixed = |k: u32| -> Option<i64> {
        Some(match k {
            0 | 1 | 7 => 1,
            2 | 3 => 2,
            4..=6 => 4,
            10..=12 => 8,
            _ => return None,
        })
    };
    match kind {
        8 => {
            let len = read_u64(file)?;
            file.seek(SeekFrom::Current(len as i64)).ok()?;
        }
        9 => {
            let inner = read_u32(file)?;
            let count = read_u64(file)?;
            if inner == 8 {
                for _ in 0..count {
                    let len = read_u64(file)?;
                    file.seek(SeekFrom::Current(len as i64)).ok()?;
                }
            } else {
                file.seek(SeekFrom::Current(fixed(inner)? * count as i64)).ok()?;
            }
        }
        k => {
            file.seek(SeekFrom::Current(fixed(k)?)).ok()?;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_safetensors(path: &Path, tensors: &[(&str, &[u64])]) {
        let mut map = serde_json::Map::new();
        for (name, shape) in tensors {
            map.insert((*name).into(), serde_json::json!({"dtype": "F16", "shape": shape, "data_offsets": [0, 0]}));
        }
        let header = serde_json::to_vec(&map).unwrap();
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend(header);
        std::fs::write(path, bytes).unwrap();
    }

    /// The same model in fp16 and in fp8 (with its scales) match; another architecture does not;
    /// two LoRAs of one base match whatever their rank.
    #[test]
    fn the_same_architecture_matches_whatever_its_precision() {
        let dir = tempfile::tempdir().unwrap();
        let fp16 = dir.path().join("a.safetensors");
        let fp8 = dir.path().join("b.safetensors");
        let other = dir.path().join("c.safetensors");
        write_safetensors(&fp16, &[("blocks.0.attn.weight", &[64, 64]), ("head.weight", &[16, 64])]);
        write_safetensors(&fp8, &[("blocks.0.attn.weight", &[64, 64]), ("blocks.0.attn.scale_weight", &[1]), ("head.weight", &[16, 64])]);
        write_safetensors(&other, &[("blocks.0.attn.weight", &[128, 128]), ("head.weight", &[16, 128])]);
        assert_eq!(signature(&fp16, false), signature(&fp8, false));
        assert_ne!(signature(&fp16, false), signature(&other, false));
        let lora_a = dir.path().join("la.safetensors");
        let lora_b = dir.path().join("lb.safetensors");
        write_safetensors(&lora_a, &[("blocks.0.attn.lora_A.weight", &[8, 64]), ("blocks.0.attn.lora_B.weight", &[64, 8])]);
        write_safetensors(&lora_b, &[("blocks.0.attn.lora_A.weight", &[32, 64]), ("blocks.0.attn.lora_B.weight", &[64, 32])]);
        assert_eq!(signature(&lora_a, true), signature(&lora_b, true));
        assert!(signature(&dir.path().join("none.safetensors"), false).is_none());
    }
}

#[cfg(test)]
mod real {
    /// On this PC: each workflow's models and what could take their place.
    #[test]
    #[ignore]
    fn the_studios_choices() {
        let Some(config) = crate::video::load_config() else { return };
        let present: Vec<String> = crate::studio::models(&config).into_iter().flat_map(|g| g.files).collect();
        let t = std::time::Instant::now();
        for w in crate::studio::workflows(&config, &present) {
            for s in w.slots {
                eprintln!("  {} {} {} -> {:?}", w.name, s.kind, s.file, s.choices);
            }
        }
        eprintln!("  in {:.1} s", t.elapsed().as_secs_f32());
    }
}
