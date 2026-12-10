//! Reading the GGUF header.
//!
//! Sizing a local server by guesswork yields either a model that spills into RAM and crawls, or
//! a needlessly trimmed context window. The metadata needed for the computation - layer count,
//! embedding dimension, attention heads - is in the file: we read it. Only the header is walked,
//! never the weights, so the operation stays instant even on a 40 GB file.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

const MAGIC: &[u8; 4] = b"GGUF";
/// Safeguard: a healthy header does not exceed a few thousand entries. Beyond that we refuse
/// rather than allocate on the strength of an integer read from a possibly corrupt file.
const MAX_KV_COUNT: u64 = 100_000;
const MAX_STRING_LEN: u64 = 64 * 1024;
const MAX_ARRAY_LEN: u64 = 1_000_000;

#[derive(Debug, thiserror::Error)]
pub enum GgufError {
    #[error("{}", po_i18n::t!("local.gguf.io", err = .0))]
    Io(#[from] io::Error),
    #[error("{}", po_i18n::t!("local.gguf.not_gguf"))]
    NotGguf,
    #[error("{}", po_i18n::t!("local.gguf.unsupported_version", version = .0))]
    UnsupportedVersion(u32),
    #[error("{}", po_i18n::t!("local.gguf.malformed", detail = .0))]
    Malformed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    U64(u64),
    I64(i64),
    F64(f64),
    Bool(bool),
    String(String),
    /// Arrays are not kept: none of the fields we need is one, and a vocabulary's token lists
    /// weigh hundreds of megabytes.
    Skipped,
}

impl Value {
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::U64(v) => Some(*v),
            Self::I64(v) if *v >= 0 => Some(*v as u64),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }
}

/// What the header tells us about a model, reduced to what sizing needs.
#[derive(Debug, Clone)]
pub struct GgufInfo {
    pub architecture: String,
    /// Number of transformer layers: determines the CPU/GPU split (`-ngl`).
    pub block_count: u32,
    pub embedding_length: u32,
    pub head_count: u32,
    /// Key/value heads: lower than `head_count` with GQA, which shrinks the cache accordingly.
    pub head_count_kv: u32,
    /// Maximum context the model was trained for.
    pub context_length: u32,
    /// File size, a direct approximation of the in-memory weight.
    pub file_size_bytes: u64,
    pub tensor_count: u64,
    /// Layers that guess the next tokens (MTP, `nextn_predict_layers`): the model carries its own
    /// draft head, which llama.cpp runs with `--spec-type draft-mtp`.
    pub draft_layers: u32,
    /// Name announced by the metadata, otherwise the file name.
    pub name: String,
    /// Who quantized it (`general.quantized_by`: "Unsloth").
    pub quantized_by: Option<String>,
    /// Its size as its makers say it (`general.size_label`: "9B").
    pub size_label: Option<String>,
    /// A table of per-layer embeddings (Qwen4's n-gram table, Gemma 3n's): a lookup, kept on the
    /// processor and read from the disk as needed by llama.cpp, never loaded on a card.
    pub per_layer_input: bool,
    /// The bytes of that table in this file (none when it is in another part of a split
    /// model): they are not weights to place.
    pub lazy_bytes: u64,
    /// One layer in this many keeps a context cache (`full_attention_interval`: 4 for the
    /// Qwen3.5/3.8/4 hybrids, whose other layers are recurrent); 1 for a plain transformer.
    pub attention_interval: u32,
    /// The size of one key (`attention.key_length`), when the model says it: Qwen4's is 256,
    /// twice what its width over its heads gives.
    pub key_length: u32,
    /// Experts of a mixture of experts (`expert_count`), 0 for a dense model.
    pub expert_count: u32,
}

impl GgufInfo {
    /// Dimension of one attention head.
    pub fn head_dim(&self) -> u32 {
        if self.key_length > 0 {
            return self.key_length;
        }
        if self.head_count == 0 {
            return 0;
        }
        self.embedding_length / self.head_count
    }

    /// KV cache bytes for `context` tokens and `parallel` simultaneous slots.
    ///
    /// Two tensors (K and V), one entry per layer, `head_count_kv` heads of `head_dim`
    /// elements. `bytes_per_element` is 2 for f16/bf16, 1 for an 8-bit quantized cache.
    pub fn kv_cache_bytes(&self, context: u32, parallel: u32, bytes_per_element: u64) -> u64 {
        self.block_count as u64 * self.kv_cache_bytes_per_layer(context, parallel, bytes_per_element)
    }

    /// KV cache bytes for **a single** layer.
    ///
    /// The distinction is not cosmetic: with partial offload, llama.cpp places each layer's
    /// cache in the memory where that layer lives. Charging the GPU for the cache of layers that
    /// stayed on the CPU amounts to reserving room for a tensor it will never host - and to
    /// offloading far fewer layers than it could.
    pub fn kv_cache_bytes_per_layer(
        &self,
        context: u32,
        parallel: u32,
        bytes_per_element: u64,
    ) -> u64 {
        let per_token = 2 * self.head_count_kv as u64 * self.head_dim() as u64 * bytes_per_element;
        // An average over the layers: only one in `attention_interval` keeps a cache.
        per_token * context as u64 * parallel.max(1) as u64 / u64::from(self.attention_interval.max(1))
    }

    /// Average weight of one layer, used to decide how many to offload to the GPU.
    pub fn bytes_per_layer(&self) -> u64 {
        if self.block_count == 0 {
            return 0;
        }
        self.weight_bytes() / self.block_count as u64
    }

    /// What has to be placed in memory: the file, without a table read from the disk.
    pub fn weight_bytes(&self) -> u64 {
        self.file_size_bytes.saturating_sub(self.lazy_bytes)
    }

    /// Are the fields essential to the computation present?
    pub fn is_usable(&self) -> bool {
        self.block_count > 0 && self.embedding_length > 0 && self.head_count > 0
    }
}

/// Reads the header of a GGUF file without touching the weights.
pub fn read_header(path: &Path) -> Result<GgufInfo, GgufError> {
    let file = File::open(path)?;
    let meta = file.metadata()?;
    let file_size_bytes = meta.len();
    // A header read already is given again while the file keeps its time and size: the
    // catalog reads every model's header at each look (`/local`, the phone's models and engines
    // pages), and a header holds the whole vocabulary - some forty milliseconds a model, even
    // from the system's cache. A file rewritten (a download going on, a new quantization under
    // the same name) changes its size or its time, and is read anew.
    let stamp = meta.modified().ok().map(|at| (path.to_path_buf(), at, file_size_bytes));
    if let Some(stamp) = &stamp
        && let Some(info) = lock_headers().get(stamp)
    {
        return Ok(info.clone());
    }
    let info = read_header_from(BufReader::with_capacity(64 * 1024, file), file_size_bytes, path)?;
    if let Some(stamp) = stamp {
        let mut headers = lock_headers();
        // Only the files' latest state is worth keeping.
        headers.retain(|(known, _, _), _| known != &stamp.0);
        headers.insert(stamp, info.clone());
    }
    Ok(info)
}

/// The headers read, by file, time and size (see [`read_header`]).
type HeaderCache = HashMap<(std::path::PathBuf, std::time::SystemTime, u64), GgufInfo>;

fn lock_headers() -> std::sync::MutexGuard<'static, HeaderCache> {
    static HEADERS: std::sync::OnceLock<std::sync::Mutex<HeaderCache>> = std::sync::OnceLock::new();
    HEADERS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Same reading, but from any stream.
///
/// A GGUF header is read front to back, never seeking backwards: that is what allows parsing
/// it as it flows through a pipe. Useful when the file cannot be opened directly - a model
/// living in WSL, for example, which only the distribution can serve.
///
/// `path` is only used to name the model when its metadata does not.
pub fn read_header_from(
    reader: impl Read,
    file_size_bytes: u64,
    path: &Path,
) -> Result<GgufInfo, GgufError> {
    // Counted: where the tensors' data starts is where the header ends.
    let mut reader = Counting { inner: reader, read: 0 };
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(GgufError::NotGguf);
    }

    let version = read_u32(&mut reader)?;
    if !(2..=3).contains(&version) {
        return Err(GgufError::UnsupportedVersion(version));
    }

    let tensor_count = read_u64(&mut reader)?;
    let kv_count = read_u64(&mut reader)?;
    if kv_count > MAX_KV_COUNT {
        return Err(GgufError::Malformed(po_i18n::t!("local.gguf.too_many_entries", count = kv_count)));
    }

    let mut kv = HashMap::new();
    for _ in 0..kv_count {
        let key = read_string(&mut reader)?;
        let value = read_value(&mut reader)?;
        kv.insert(key, value);
    }

    let architecture = kv
        .get("general.architecture")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();

    // Dimensional keys are prefixed by the architecture: `llama.block_count`,
    // `qwen3.block_count`... hence the lookup by suffix.
    let dim = |suffix: &str| -> u32 {
        kv.get(&format!("{architecture}.{suffix}"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32
    };

    let head_count = dim("attention.head_count");
    let head_count_kv = match dim("attention.head_count_kv") {
        // Without declared GQA, each head has its own cache.
        0 => head_count,
        n => n,
    };

    let name = kv
        .get("general.name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
        });

    let draft_layers = dim("nextn_predict_layers");
    let per_layer_input = dim("embedding_length_per_layer_input") > 0;
    let attention_interval = dim("full_attention_interval").max(1);
    let key_length = dim("attention.key_length");
    let expert_count = dim("expert_count");
    // The per-layer table's own size, from the tensors' places in the file: only for the models
    // that have one, the others' headers are read no further.
    let lazy_bytes = if per_layer_input && tensor_count < 1_000_000 {
        let alignment = kv.get("general.alignment").and_then(Value::as_u64).filter(|a| *a > 0).unwrap_or(32);
        lazy_table_bytes(&mut reader, tensor_count, alignment, file_size_bytes).unwrap_or(0)
    } else {
        0
    };
    let text = |key: &str| kv.get(key).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
    let quantized_by = text("general.quantized_by");
    let size_label = sane_size_label(text("general.size_label"), &name);
    Ok(GgufInfo {
        quantized_by,
        size_label,
        block_count: dim("block_count"),
        embedding_length: dim("embedding_length"),
        context_length: dim("context_length"),
        head_count,
        head_count_kv,
        architecture,
        file_size_bytes,
        tensor_count,
        draft_layers,
        name,
        per_layer_input,
        lazy_bytes,
        attention_interval,
        key_length,
        expert_count,
    })
}

/// A reader that counts what it gave.
struct Counting<R> {
    inner: R,
    read: u64,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        Ok(n)
    }
}

/// The bytes of `per_layer_token_embd.weight` in this file, from the tensor list that follows
/// the metadata: up to the next tensor's data, or to the file's end.
fn lazy_table_bytes<R: Read>(reader: &mut Counting<R>, tensor_count: u64, alignment: u64, file_size: u64) -> Result<u64, GgufError> {
    let mut table = None;
    let mut offsets = Vec::with_capacity(tensor_count as usize);
    for _ in 0..tensor_count {
        let name = read_string(reader)?;
        let dims = read_u32(reader)?;
        if dims > 8 {
            return Err(GgufError::Malformed(format!("{name}: {dims} dimensions")));
        }
        for _ in 0..dims {
            read_u64(reader)?;
        }
        read_u32(reader)?;
        let offset = read_u64(reader)?;
        if name == "per_layer_token_embd.weight" {
            table = Some(offset);
        }
        offsets.push(offset);
    }
    let Some(start) = table else { return Ok(0) };
    let data = reader.read.div_ceil(alignment) * alignment;
    let end = offsets.iter().copied().filter(|o| *o > start).min().unwrap_or(file_size.saturating_sub(data));
    Ok(end.saturating_sub(start))
}

fn read_u32(reader: &mut impl Read) -> Result<u32, GgufError> {
    let mut buf = [0u8; 4];
    reader.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u64(reader: &mut impl Read) -> Result<u64, GgufError> {
    let mut buf = [0u8; 8];
    reader.read_exact(&mut buf)?;
    Ok(u64::from_le_bytes(buf))
}

fn read_string(reader: &mut impl Read) -> Result<String, GgufError> {
    let len = read_u64(reader)?;
    if len > MAX_STRING_LEN {
        return Err(GgufError::Malformed(po_i18n::t!("local.gguf.string_too_long", len = len)));
    }
    let mut buf = vec![0u8; len as usize];
    reader.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn read_value(reader: &mut impl Read) -> Result<Value, GgufError> {
    let type_id = read_u32(reader)?;
    read_typed(reader, type_id)
}

fn read_typed(reader: &mut impl Read, type_id: u32) -> Result<Value, GgufError> {
    let mut take = |n: usize| -> Result<Vec<u8>, GgufError> {
        let mut buf = vec![0u8; n];
        reader.read_exact(&mut buf)?;
        Ok(buf)
    };

    Ok(match type_id {
        0 => Value::U64(take(1)?[0] as u64),
        1 => Value::I64(take(1)?[0] as i8 as i64),
        2 => Value::U64(u16::from_le_bytes(take(2)?.try_into().unwrap()) as u64),
        3 => Value::I64(i16::from_le_bytes(take(2)?.try_into().unwrap()) as i64),
        4 => Value::U64(u32::from_le_bytes(take(4)?.try_into().unwrap()) as u64),
        5 => Value::I64(i32::from_le_bytes(take(4)?.try_into().unwrap()) as i64),
        6 => Value::F64(f32::from_le_bytes(take(4)?.try_into().unwrap()) as f64),
        7 => Value::Bool(take(1)?[0] != 0),
        8 => Value::String(read_string(reader)?),
        9 => {
            // Array: we skip its content without allocating it. Vocabularies make them hundreds
            // of thousands of entries long, and none is of any use to us.
            let element_type = read_u32(reader)?;
            let len = read_u64(reader)?;
            if len > MAX_ARRAY_LEN {
                return Err(GgufError::Malformed(po_i18n::t!("local.gguf.array_too_long", len = len)));
            }
            skip_array(reader, element_type, len)?;
            Value::Skipped
        }
        10 => Value::U64(read_u64(reader)?),
        11 => Value::I64(i64::from_le_bytes(take(8)?.try_into().unwrap())),
        12 => Value::F64(f64::from_le_bytes(take(8)?.try_into().unwrap())),
        other => return Err(GgufError::Malformed(po_i18n::t!("local.gguf.unknown_value_type", type_id = other))),
    })
}

fn skip_array(
    reader: &mut impl Read,
    element_type: u32,
    len: u64,
) -> Result<(), GgufError> {
    // Fixed-size types are skipped in one go; strings and nested arrays must be walked, their
    // length being carried by each element.
    let fixed_size = match element_type {
        0 | 1 | 7 => Some(1),
        2..=3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    };

    match fixed_size {
        Some(size) => {
            // We consume rather than seek: a header must be readable as it flows through a pipe,
            // where there is no position to set - which is how a model served by a WSL
            // distribution arrives.
            io::copy(&mut reader.take(size * len), &mut io::sink())?;
        }
        None => {
            for _ in 0..len {
                read_typed(reader, element_type)?;
            }
        }
    }
    Ok(())
}

/// The size label, unless it is a converter's `experts x size` of a big mixture (Qwen4 35B A3B's
/// says "256x23B"): then the size its name gives ("35B-A3B"), or none. Mixtral's "8x7B" is kept.
fn sane_size_label(label: Option<String>, name: &str) -> Option<String> {
    let label = label?;
    let experts = label.split_once(['x', 'X']).and_then(|(n, _)| n.parse::<u32>().ok());
    if experts.is_none_or(|n| n <= 16) {
        return Some(label);
    }
    // "Qwen4-35B-A3B": the whole and the active size, from the name.
    let parts: Vec<&str> = name.split(['-', '_', ' ', '.']).collect();
    let is_size = |p: &str| p.len() > 1 && p.ends_with(['B', 'b']) && p[..p.len() - 1].chars().all(|c| c.is_ascii_digit());
    let total = parts.iter().position(|p| is_size(p))?;
    // "Llama-4-Maverick-17B-128E": that size is the active one, its experts counted after it -
    // the converter's "128x17B" says more than "17B".
    if parts.get(total + 1).is_some_and(|n| n.len() > 1 && n.ends_with(['E', 'e']) && n[..n.len() - 1].chars().all(|c| c.is_ascii_digit())) {
        return Some(label);
    }
    match parts.get(total + 1) {
        Some(active) if active.len() > 2 && active.starts_with(['A', 'a']) && is_size(&active[1..]) => Some(format!("{}-{}", parts[total], active)),
        _ => Some(parts[total].to_owned()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_big_mixture_s_size_is_the_one_its_name_gives() {
        use super::sane_size_label as l;
        assert_eq!(l(Some("256x23B".into()), "Qwen4-35B-A3B"), Some("35B-A3B".into()));
        assert_eq!(l(Some("128x10B".into()), "Some Model 120B"), Some("120B".into()));
        assert_eq!(l(Some("256x23B".into()), "qwen4"), None);
        assert_eq!(l(Some("8x7B".into()), "Mixtral"), Some("8x7B".into()));
        assert_eq!(l(Some("128x17B".into()), "Llama-4-Maverick-17B-128E-Instruct"), Some("128x17B".into()));
        assert_eq!(l(Some("9B".into()), "Qwen3.5-9B"), Some("9B".into()));
    }

    use super::*;
    use std::io::Write;

    /// Builds a minimal but conforming synthetic GGUF, to test the parser without depending on
    /// a multi-gigabyte model on disk.
    struct GgufBuilder {
        kv: Vec<u8>,
        count: u64,
    }

    impl GgufBuilder {
        fn new() -> Self {
            Self { kv: Vec::new(), count: 0 }
        }

        fn string(mut self, key: &str, value: &str) -> Self {
            self.push_key(key);
            self.kv.extend_from_slice(&8u32.to_le_bytes());
            self.kv.extend_from_slice(&(value.len() as u64).to_le_bytes());
            self.kv.extend_from_slice(value.as_bytes());
            self.count += 1;
            self
        }

        fn u32(mut self, key: &str, value: u32) -> Self {
            self.push_key(key);
            self.kv.extend_from_slice(&4u32.to_le_bytes());
            self.kv.extend_from_slice(&value.to_le_bytes());
            self.count += 1;
            self
        }

        /// An array of strings, like a vocabulary: must be skipped without being allocated.
        fn string_array(mut self, key: &str, values: &[&str]) -> Self {
            self.push_key(key);
            self.kv.extend_from_slice(&9u32.to_le_bytes());
            self.kv.extend_from_slice(&8u32.to_le_bytes());
            self.kv.extend_from_slice(&(values.len() as u64).to_le_bytes());
            for value in values {
                self.kv.extend_from_slice(&(value.len() as u64).to_le_bytes());
                self.kv.extend_from_slice(value.as_bytes());
            }
            self.count += 1;
            self
        }

        fn u32_array(mut self, key: &str, values: &[u32]) -> Self {
            self.push_key(key);
            self.kv.extend_from_slice(&9u32.to_le_bytes());
            self.kv.extend_from_slice(&4u32.to_le_bytes());
            self.kv.extend_from_slice(&(values.len() as u64).to_le_bytes());
            for value in values {
                self.kv.extend_from_slice(&value.to_le_bytes());
            }
            self.count += 1;
            self
        }

        fn push_key(&mut self, key: &str) {
            self.kv.extend_from_slice(&(key.len() as u64).to_le_bytes());
            self.kv.extend_from_slice(key.as_bytes());
        }

        fn write(self, path: &Path) {
            let mut out = Vec::new();
            out.extend_from_slice(MAGIC);
            out.extend_from_slice(&3u32.to_le_bytes());
            out.extend_from_slice(&42u64.to_le_bytes()); // tensor_count
            out.extend_from_slice(&self.count.to_le_bytes());
            out.extend_from_slice(&self.kv);
            File::create(path).unwrap().write_all(&out).unwrap();
        }
    }

    /// A model with a per-layer table (Qwen4): its bytes are measured from the tensor list, kept
    /// out of the weights to place, and the table is kept on the processor without a draft head.
    #[test]
    fn a_per_layer_table_is_measured_and_left_on_the_processor() {
        let builder = GgufBuilder::new()
            .string("general.architecture", "qwen4exp")
            .u32("qwen4exp.block_count", 41)
            .u32("qwen4exp.embedding_length", 2048)
            .u32("qwen4exp.attention.head_count", 16)
            .u32("qwen4exp.embedding_length_per_layer_input", 128)
            .u32("qwen4exp.nextn_predict_layers", 1);
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&2u64.to_le_bytes());
        out.extend_from_slice(&builder.count.to_le_bytes());
        out.extend_from_slice(&builder.kv);
        // Two tensors: the table at 0 (6 000 bytes), then a weight at 6 016.
        for (name, offset) in [("per_layer_token_embd.weight", 0u64), ("blk.0.ffn_up_exps.weight", 6016)] {
            out.extend_from_slice(&(name.len() as u64).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&100u64.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&offset.to_le_bytes());
        }
        let size = out.len() as u64 + 32 + 10_000;
        let info = read_header_from(&out[..], size, Path::new("q.gguf")).unwrap();
        assert!(info.per_layer_input);
        assert_eq!(info.lazy_bytes, 6016);
        assert_eq!(info.weight_bytes(), size - 6016);
        let plan = crate::plan::plan(&info, &crate::Hardware::default(), &crate::PlanRequest::default());
        assert!(!plan.mtp, "no draft head for a model with a per-layer table");
        let args = plan.to_args().join(" ");
        assert!(args.contains("--override-tensor per_layer_token_embd=CPU"), "{args}");
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("po-gguf-{name}-{}.gguf", std::process::id()));
        path
    }

    fn qwen_model(path: &Path) {
        GgufBuilder::new()
            .string("general.architecture", "qwen3")
            .string("general.name", "Qwen3 27B")
            .u32("qwen3.block_count", 48)
            .u32("qwen3.embedding_length", 5120)
            .u32("qwen3.attention.head_count", 40)
            .u32("qwen3.attention.head_count_kv", 8)
            .u32("qwen3.context_length", 32768)
            .string_array("tokenizer.ggml.tokens", &["a", "b", "c"])
            .u32_array("tokenizer.ggml.token_type", &[1, 1, 1])
            .write(path);
    }

    #[test]
    fn reads_the_useful_dimensions() {
        let path = temp_path("qwen");
        qwen_model(&path);

        let info = read_header(&path).unwrap();
        assert_eq!(info.architecture, "qwen3");
        assert_eq!(info.name, "Qwen3 27B");
        assert_eq!(info.block_count, 48);
        assert_eq!(info.head_count_kv, 8);
        assert_eq!(info.context_length, 32768);
        assert_eq!(info.tensor_count, 42);
        assert_eq!(info.head_dim(), 128, "5120 / 40");
        assert!(info.is_usable());

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn kv_cache_follows_gqa_geometry() {
        let path = temp_path("kv");
        qwen_model(&path);
        let info = read_header(&path).unwrap();

        // K and V, 48 layers, 8 KV heads of 128 elements: 98,304 elements per token,
        // i.e. 196,608 bytes in f16.
        let per_token = info.kv_cache_bytes(1, 1, 2);
        assert_eq!(per_token, 196_608);

        // Linear in context as in parallelism.
        assert_eq!(info.kv_cache_bytes(8192, 1, 2), 196_608 * 8192);
        assert_eq!(info.kv_cache_bytes(8192, 4, 2), 196_608 * 8192 * 4);
        // An 8-bit quantized cache halves the bill.
        assert_eq!(info.kv_cache_bytes(8192, 1, 1), 196_608 * 8192 / 2);

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn without_declared_gqa_kv_heads_equal_heads() {
        let path = temp_path("nogqa");
        GgufBuilder::new()
            .string("general.architecture", "llama")
            .u32("llama.block_count", 32)
            .u32("llama.embedding_length", 4096)
            .u32("llama.attention.head_count", 32)
            .write(&path);

        let info = read_header(&path).unwrap();
        assert_eq!(info.head_count_kv, 32);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_header_is_read_again_only_once_its_file_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.gguf");
        qwen_model(&path);
        assert_eq!(read_header(&path).unwrap().block_count, 48);

        // Same time and same size: the header already read is given, the file not parsed (here
        // it no longer even is a model).
        let meta = std::fs::metadata(&path).unwrap();
        std::fs::write(&path, vec![0u8; meta.len() as usize]).unwrap();
        File::options().write(true).open(&path).unwrap().set_modified(meta.modified().unwrap()).unwrap();
        assert_eq!(read_header(&path).unwrap().block_count, 48);

        // Rewritten for real (another size): read anew.
        GgufBuilder::new()
            .string("general.architecture", "llama")
            .u32("llama.block_count", 32)
            .u32("llama.embedding_length", 4096)
            .u32("llama.attention.head_count", 32)
            .write(&path);
        assert_eq!(read_header(&path).unwrap().block_count, 32);
        // Not a model any more: the error comes back, not the header kept.
        File::create(&path).unwrap().write_all(b"this is not a model").unwrap();
        assert!(matches!(read_header(&path), Err(GgufError::NotGguf)));
        // Gone: an error, whatever was read before.
        std::fs::remove_file(&path).unwrap();
        assert!(read_header(&path).is_err());
    }

    #[test]
    fn rejects_a_file_that_is_not_gguf() {
        let path = temp_path("bogus");
        File::create(&path).unwrap().write_all(b"this is not a model").unwrap();
        assert!(matches!(read_header(&path), Err(GgufError::NotGguf)));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_model_without_dimensions_is_flagged_unusable() {
        let path = temp_path("empty");
        GgufBuilder::new().string("general.architecture", "mystery").write(&path);

        let info = read_header(&path).unwrap();
        assert!(!info.is_usable(), "we must refuse to size blindly");
        assert_eq!(info.head_dim(), 0, "and not divide by zero");
        assert_eq!(info.bytes_per_layer(), 0);
        std::fs::remove_file(&path).ok();
    }
}
