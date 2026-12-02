//! A model's name as people read it: `qwen3.8-flash-next-iq3_xxs.gguf` is "Qwen3.8 Flash Next".
//!
//! The file names and server ids of local models carry the quantization, the format, the shard,
//! the uploader and tags; what the user wants to see is the model. Rules, no model: they are
//! instant and predictable. What they cannot sort out ([`DisplayName::sure`] false) is left to a
//! later, optional pass, and the user's own name for a model always wins over both.

/// What a model id says, split: the name to show, and what goes beside it when it matters.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DisplayName {
    /// "Qwen3.8 Flash Next".
    pub name: String,
    /// The quantization, as given: "IQ3_XXS", "Q4_K_M".
    pub quant: Option<String>,
    /// A variant Po or the uploader added: "uncensored", "coder".
    pub variant: Option<String>,
    /// Who published it, when the id starts with them: "Unsloth", "ISTA-DASLab".
    pub origin: Option<String>,
    /// The rules recognized every part of the id.
    pub sure: bool,
}

/// Uploaders and vendors put in front of a model's own name.
const ORGS: &[&str] = &["nvidia", "unsloth", "bartowski", "lmstudio", "community", "thebloke", "mradermacher", "ggml", "org", "hf", "ista", "daslab"];
/// Format and method tags that say nothing of the model itself.
const NOISE: &[&str] = &["gguf", "ud", "gsq", "rco", "imatrix", "it", "instruct", "chat", "hf", "fp16", "bf16", "f16", "f32", "fp8", "int8", "int4", "awq", "gptq", "exl2", "mlx", "nvfp4", "mxfp4"];
/// Variants worth a word beside the name.
const VARIANTS: &[&str] = &["uncensored", "abliterated", "coder", "vision", "thinking", "reasoning", "distill", "dev", "base"];

fn is_quant(token: &str) -> bool {
    let t = token.to_ascii_uppercase();
    let bytes = t.as_bytes();
    // Q4_K_M, Q8_0, IQ3_XXS, IQ2_XS, TQ1_0, Q4: a Q, a digit, then letters, digits and underscores.
    let rest = t.strip_prefix("IQ").or_else(|| t.strip_prefix("TQ")).or_else(|| t.strip_prefix('Q'));
    match rest {
        Some(r) => r.chars().next().is_some_and(|c| c.is_ascii_digit()) && r.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
        None => bytes.len() > 3 && t.ends_with("BIT") && t[..t.len() - 3].chars().all(|c| c.is_ascii_digit()),
    }
}

/// A size: 9B, 0.8B, 35B, E4B, A3B, 8x7B.
fn is_size(token: &str) -> bool {
    let t = token.to_ascii_uppercase();
    let core = t.trim_start_matches('E').trim_start_matches('A');
    core.ends_with('B') && core.len() > 1 && core[..core.len() - 1].chars().all(|c| c.is_ascii_digit() || c == '.' || c == 'X')
}

/// A shard marker (`00001`, `of`, `00002`).
fn is_shard_part(token: &str) -> bool {
    token.eq_ignore_ascii_case("of") || (token.len() == 5 && token.starts_with('0') && token.chars().all(|c| c.is_ascii_digit()))
}

/// The end of a quantization written with a dash (`iq3-xxs`, `q4-k-m`).
fn is_quant_suffix(token: &str) -> bool {
    matches!(token.to_ascii_lowercase().as_str(), "xxs" | "xs" | "s" | "m" | "l" | "xl" | "k" | "k_s" | "k_m" | "k_l" | "k_xl" | "0" | "1")
}

fn capitalized(token: &str) -> String {
    if is_size(token) {
        return token.to_ascii_uppercase();
    }
    // A word already written with capitals (E4B, LFM3, OxCoder) is kept as its author wrote it.
    if token.chars().any(|c| c.is_ascii_uppercase()) {
        return token.to_owned();
    }
    let mut chars = token.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// An uploader as people write it.
fn org_name(lower: &str) -> String {
    match lower {
        "unsloth" => "Unsloth".into(),
        "ista" | "daslab" => "ISTA-DASLab".into(),
        "nvidia" => "NVIDIA".into(),
        "lmstudio" | "community" => "LM Studio".into(),
        "thebloke" => "TheBloke".into(),
        other => other.to_owned(),
    }
}

/// The name to show for model `id` (a file name, a path or a server's model id).
pub fn display_name(id: &str) -> DisplayName {
    let file = id.rsplit(['/', '\\']).next().unwrap_or(id);
    let stem = file.strip_suffix(".gguf").or_else(|| file.strip_suffix(".GGUF")).unwrap_or(file);
    // A quantization glued by a dot (`AgenticQwen-8B.Q4_K_M`) is a token of its own.
    let mut raw: Vec<String> = Vec::new();
    for part in stem.split(['-', ' ']) {
        match part.split_once('.') {
            Some((head, tail)) if is_quant(tail) => {
                raw.push(head.to_owned());
                raw.push(tail.to_owned());
            }
            _ => raw.push(part.to_owned()),
        }
    }
    let mut out = DisplayName { sure: true, ..DisplayName::default() };
    let mut words: Vec<String> = Vec::new();
    let mut after_quant = false;
    for token in raw.into_iter().filter(|t| !t.is_empty()) {
        if is_quant(&token) {
            out.quant.get_or_insert_with(|| token.to_ascii_uppercase());
            after_quant = true;
            continue;
        }
        if after_quant && is_quant_suffix(&token) {
            if let Some(quant) = out.quant.as_mut() {
                quant.push('_');
                quant.push_str(&token.to_ascii_uppercase());
            }
            continue;
        }
        after_quant = false;
        // An uploader's prefix joined by an underscore (`Nanbeige_Nanbeige4.2`): its pieces.
        for piece in token.split('_').filter(|p| !p.is_empty()) {
            let lower = piece.to_ascii_lowercase();
            if words.is_empty() && ORGS.contains(&lower.as_str()) {
                out.origin.get_or_insert_with(|| org_name(&lower));
                continue;
            }
            if is_shard_part(piece) || NOISE.contains(&lower.as_str()) {
                continue;
            }
            if VARIANTS.contains(&lower.as_str()) && !words.is_empty() {
                out.variant = Some(match out.variant.take() {
                    Some(before) if !before.split(" · ").any(|v| v == lower) => format!("{before} · {lower}"),
                    Some(before) => before,
                    None => lower,
                });
                continue;
            }
            // `Nanbeige` then `Nanbeige4.2`: the first was the uploader repeating the name.
            if words.last().is_some_and(|last| lower.starts_with(&last.to_ascii_lowercase()) && lower.len() > last.len()) {
                words.pop();
            }
            words.push(capitalized(piece));
        }
    }
    out.name = words.join(" ");
    // Long or empty: the rules may have kept noise or dropped the name.
    if out.name.is_empty() || words.len() > 5 {
        out.sure = false;
    }
    if out.name.is_empty() {
        out.name = stem.to_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(id: &str) -> String {
        display_name(id).name
    }

    #[test]
    fn who_published_a_model_is_kept_beside_its_name() {
        let named = display_name("unsloth_Qwen3.5-9B-Q4_K_M.gguf");
        assert_eq!(named.origin.as_deref(), Some("Unsloth"));
        assert_eq!(named.quant.as_deref(), Some("Q4_K_M"));
        assert!(!named.name.to_lowercase().contains("unsloth"), "{}", named.name);
        assert_eq!(display_name("Qwen3.5-9B-Q4_K_M.gguf").origin, None);
    }

    #[test]
    fn local_files_read_as_their_model() {
        assert_eq!(name("qwen3.8-flash-next-iq3-xxs.gguf"), "Qwen3.8 Flash Next");
        assert_eq!(name("qwen3.8-flash-next-iq3_xxs.gguf"), "Qwen3.8 Flash Next");
        assert_eq!(name(r"D:\Models\IQ3_XXS\Qwen3.8-Flash-Next-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf"), "Qwen3.8 Flash Next");
        assert_eq!(name("Qwen3.5-9B-Q4_K_M.gguf"), "Qwen3.5 9B");
        assert_eq!(name("Qwen3.5-0.8B-Q4_K_M.gguf"), "Qwen3.5 0.8B");
        assert_eq!(name("gemma-4-E4B-it-Q4_K_M.gguf"), "Gemma 4 E4B");
        assert_eq!(name("NVIDIA-Nemotron-3-Nano-4B-Q4_K_M.gguf"), "Nemotron 3 Nano 4B");
        assert_eq!(name("NVIDIA-Nemotron-3.5-Bolt-E4B-UD-Q4_K_XL.gguf"), "Nemotron 3.5 Bolt E4B");
        assert_eq!(name("Nanbeige_Nanbeige4.2-3B-Q4_K_M.gguf"), "Nanbeige4.2 3B");
        assert_eq!(name("AgenticQwen-8B.Q4_K_M.gguf"), "AgenticQwen 8B");
        assert_eq!(name("granite-4.2-8b-Q4_K_M.gguf"), "Granite 4.2 8B");
        assert_eq!(name("LFM3-1.7B-Q4_K_M.gguf"), "LFM3 1.7B");
        assert_eq!(name("Spark-X2.6-4B-Q8_0.gguf"), "Spark X2.6 4B");
        assert_eq!(name("Ornith-1.5-9B-Q4_K_M.gguf"), "Ornith 1.5 9B");
        assert_eq!(name("OxCoder-9B-MERNIK-5100-Q4.gguf"), "OxCoder 9B MERNIK 5100");
        assert_eq!(display_name("qwen3.8-flash-next-iq3-xxs.gguf").quant.as_deref(), Some("IQ3_XXS"));
    }

    #[test]
    fn the_quantization_and_a_variant_are_kept_aside() {
        let n = display_name("qwen3.8-flash-next-iq3_xxs-uncensored");
        assert_eq!(n.name, "Qwen3.8 Flash Next");
        assert_eq!(n.quant.as_deref(), Some("IQ3_XXS"));
        assert_eq!(n.variant.as_deref(), Some("uncensored"));
        assert!(n.sure);
    }

    #[test]
    fn what_the_rules_cannot_sort_out_is_said() {
        assert!(!display_name("a-b-c-d-e-f-g").sure);
        assert_eq!(display_name("Q4_K_M.gguf").name, "Q4_K_M");
    }
}
