//! Downloading a recommended model from Hugging Face: every file of it (a split model has
//! several), each checked against the SHA-256 Hugging Face publishes for it, resumed where it
//! stopped when a download was cut. It lands in the user's models folder, which llama.cpp's
//! detection already searches.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::Digest;

/// A file of a model repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFile {
    /// Its path in the repository.
    pub path: String,
    pub size: u64,
    /// Hex SHA-256.
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
struct TreeEntry {
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    lfs: Option<Lfs>,
}

#[derive(Debug, Deserialize)]
struct Lfs {
    oid: String,
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("po/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap_or_default()
}

/// The other shards of a split file: `…-00001-of-00003.gguf` → all three; any other file alone.
pub fn shards(file: &str) -> Vec<String> {
    let Some(at) = file.rfind("-of-") else { return vec![file.to_owned()] };
    let (head, tail) = file.split_at(at);
    let count: String = tail[4..].chars().take_while(char::is_ascii_digit).collect();
    let digits = count.len();
    let (Some(dash), Ok(total)) = (head.rfind('-'), count.parse::<usize>()) else { return vec![file.to_owned()] };
    let rest = &tail[4 + digits..];
    (1..=total).map(|n| format!("{}-{n:0digits$}-of-{count}{rest}", &head[..dash])).collect()
}

/// The files to download for `file` of `repo` (its shards), with their sizes and checksums.
pub async fn files_of(repo: &str, file: &str) -> Result<Vec<RepoFile>, String> {
    let dir = file.rsplit_once('/').map_or("", |(d, _)| d);
    let url = format!("https://huggingface.co/api/models/{repo}/tree/main/{dir}");
    let response = client().get(&url).send().await.map_err(|e| format!("Hugging Face: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("Hugging Face: {} for {repo}", response.status()));
    }
    let entries: Vec<TreeEntry> = response.json().await.map_err(|e| format!("Hugging Face: {e}"))?;
    shards(file)
        .into_iter()
        .map(|wanted| {
            let entry = entries.iter().find(|e| e.path == wanted).ok_or_else(|| format!("{repo}: no file {wanted}"))?;
            let sha256 = entry.lfs.as_ref().map(|l| l.oid.to_lowercase()).ok_or_else(|| format!("{wanted}: no checksum published - refused"))?;
            Ok(RepoFile { path: wanted, size: entry.size, sha256 })
        })
        .collect()
}

/// Downloads any address (a model page Hugging Face does not hold: Civitai...) to `target`,
/// resumed when cut. No checksum is published there: the SHA-256 of what came is returned, for
/// the user to compare.
pub async fn download_url(url: &str, target: &Path, progress: &(dyn Fn(u64, u64) + Send + Sync)) -> Result<String, String> {
    use futures_util::StreamExt;
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let partial = target.with_file_name(format!("{name}.partial"));
    let mut hasher = sha2::Sha256::new();
    let mut have = if partial.exists() { hash_existing(&partial, &mut hasher).map_err(|e| e.to_string())? } else { 0 };
    let mut request = client().get(url);
    if have > 0 {
        request = request.header("Range", format!("bytes={have}-"));
    }
    let response = request.send().await.map_err(|e| format!("{name}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("{name}: {} from {url}", response.status()));
    }
    if have > 0 && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        hasher = sha2::Sha256::new();
        have = 0;
    }
    let kind = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    if kind.starts_with("text/html") {
        return Err(format!("{url} gives a web page, not a file: give the file's own download address"));
    }
    let total = have + response.content_length().unwrap_or(0);
    let mut out = std::fs::OpenOptions::new().create(true).append(have > 0).write(true).truncate(have == 0).open(&partial).map_err(|e| e.to_string())?;
    let mut done = have;
    let mut stream = response.bytes_stream();
    let mut last = std::time::Instant::now();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("{name}: {e} (it will go on from here next time)"))?;
        hasher.update(&chunk);
        out.write_all(&chunk).map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        if last.elapsed() > std::time::Duration::from_millis(500) {
            progress(done, total);
            last = std::time::Instant::now();
        }
    }
    drop(out);
    std::fs::rename(&partial, target).map_err(|e| e.to_string())?;
    progress(done, done);
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Every file of a repository (its whole tree), with sizes and checksums when published.
pub async fn tree(repo: &str) -> Result<Vec<RepoFile>, String> {
    let url = format!("https://huggingface.co/api/models/{repo}/tree/main?recursive=true");
    let response = client().get(&url).send().await.map_err(|e| format!("Hugging Face: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("Hugging Face: {} for {repo}", response.status()));
    }
    let entries: Vec<TreeEntry> = response.json().await.map_err(|e| format!("Hugging Face: {e}"))?;
    Ok(entries.into_iter().map(|e| RepoFile { sha256: e.lfs.map(|l| l.oid.to_lowercase()).unwrap_or_default(), path: e.path, size: e.size }).collect())
}

/// Repositories whose name matches `query`, the most downloaded first (`author` to keep one
/// publisher's).
pub async fn search(query: &str, author: Option<&str>, limit: usize) -> Result<Vec<String>, String> {
    #[derive(Deserialize)]
    struct Found {
        id: String,
    }
    let mut request = client().get("https://huggingface.co/api/models").query(&[("search", query), ("sort", "downloads"), ("limit", &limit.to_string())]);
    if let Some(author) = author {
        request = request.query(&[("author", author)]);
    }
    let response = request.send().await.map_err(|e| format!("Hugging Face: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("Hugging Face: {}", response.status()));
    }
    let found: Vec<Found> = response.json().await.map_err(|e| format!("Hugging Face: {e}"))?;
    Ok(found.into_iter().map(|f| f.id).collect())
}

/// Repositories of GGUF files whose name matches `query`, the most downloaded first.
pub async fn search_gguf(query: &str, limit: usize) -> Result<Vec<String>, String> {
    #[derive(Deserialize)]
    struct Found {
        id: String,
    }
    let request = client()
        .get("https://huggingface.co/api/models")
        .query(&[("search", query), ("filter", "gguf"), ("sort", "downloads"), ("limit", &limit.to_string())]);
    let response = request.send().await.map_err(|e| format!("Hugging Face: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("Hugging Face: {}", response.status()));
    }
    let found: Vec<Found> = response.json().await.map_err(|e| format!("Hugging Face: {e}"))?;
    Ok(found.into_iter().map(|f| f.id).collect())
}

/// A repository's GGUF models: one entry a model (its first file, a split model counted whole),
/// with its total size. Draft heads and vision projectors (`mmproj`) are left out.
pub async fn gguf_models(repo: &str) -> Result<Vec<(String, u64)>, String> {
    let files = tree(repo).await?;
    let mut out: Vec<(String, u64)> = Vec::new();
    for f in files.iter().filter(|f| f.path.to_lowercase().ends_with(".gguf")) {
        let lower = f.path.to_lowercase();
        if lower.contains("mmproj") || lower.contains("imatrix") || lower.contains("-mtp") || (lower.contains("-of-") && !lower.contains("-00001-of-")) {
            continue;
        }
        let total: u64 = if lower.contains("-00001-of-") {
            let shards = shards(&f.path);
            files.iter().filter(|g| shards.contains(&g.path)).map(|g| g.size).sum()
        } else {
            f.size
        };
        out.push((f.path.clone(), total));
    }
    out.sort_by_key(|(_, size)| *size);
    Ok(out)
}

/// Where models go: the first models folder the user gave llama.cpp, else Po's own.
pub fn models_dir() -> PathBuf {
    let prefs = crate::prefs::LocalPrefs::load();
    if let Some(dir) = prefs.llama_models_dirs().into_iter().map(PathBuf::from).find(|d| d.is_dir()) {
        return dir;
    }
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("po").join("models")
}

/// SHA-256 of what a file already holds (a download to resume).
fn hash_existing(path: &Path, hasher: &mut sha2::Sha256) -> std::io::Result<u64> {
    let mut file = std::fs::File::open(path)?;
    let mut buffer = vec![0u8; 1 << 20];
    let mut total = 0;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(total);
        }
        hasher.update(&buffer[..n]);
        total += n as u64;
    }
}

/// Downloads every file of `repo:file` into `into/<repo name>/`; the path of the first. A cut
/// download goes on from where it stopped next time; a wrong checksum removes the file.
pub async fn download(
    repo: &str,
    file: &str,
    into: &Path,
    progress: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<PathBuf, String> {
    download_into(repo, file, &into.join(repo.rsplit('/').next().unwrap_or(repo)), progress).await
}

/// Downloads every file of `repo:file` straight into `folder` (a ComfyUI models folder, where a
/// workflow names the file alone); the path of the first. Resumed and checked as [`download`].
pub async fn download_into(repo: &str, file: &str, folder: &Path, progress: &(dyn Fn(u64, u64) + Send + Sync)) -> Result<PathBuf, String> {
    use futures_util::StreamExt;
    let files = files_of(repo, file).await?;
    let folder = folder.to_path_buf();
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let total: u64 = files.iter().map(|f| f.size).sum();
    let mut done = 0u64;
    let mut first = None;
    for f in &files {
        let name = f.path.rsplit('/').next().unwrap_or(&f.path);
        let target = folder.join(name);
        first.get_or_insert_with(|| target.clone());
        if target.metadata().is_ok_and(|m| m.len() == f.size) {
            done += f.size;
            progress(done, total);
            continue;
        }
        let partial = folder.join(format!("{name}.partial"));
        let mut hasher = sha2::Sha256::new();
        let mut have = if partial.exists() { hash_existing(&partial, &mut hasher).map_err(|e| e.to_string())? } else { 0 };
        if have > f.size {
            let _ = std::fs::remove_file(&partial);
            hasher = sha2::Sha256::new();
            have = 0;
        }
        let url = format!("https://huggingface.co/{repo}/resolve/main/{}", f.path);
        let mut request = client().get(&url);
        if have > 0 {
            request = request.header("Range", format!("bytes={have}-"));
        }
        let response = request.send().await.map_err(|e| format!("{name}: {e}"))?;
        if !response.status().is_success() {
            return Err(format!("{name}: {}", response.status()));
        }
        // A server that ignores the range sends it all again: started afresh.
        if have > 0 && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            hasher = sha2::Sha256::new();
            have = 0;
        }
        let mut out = std::fs::OpenOptions::new().create(true).append(have > 0).write(true).truncate(have == 0).open(&partial).map_err(|e| e.to_string())?;
        done += have;
        let mut stream = response.bytes_stream();
        let mut last = std::time::Instant::now();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("{name}: {e} (it will go on from here next time)"))?;
            hasher.update(&chunk);
            out.write_all(&chunk).map_err(|e| e.to_string())?;
            done += chunk.len() as u64;
            if last.elapsed() > std::time::Duration::from_millis(500) {
                progress(done, total);
                last = std::time::Instant::now();
            }
        }
        drop(out);
        let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != f.sha256 {
            let _ = std::fs::remove_file(&partial);
            return Err(format!("{name}: checksum {got} is not the published {} - the file was removed", f.sha256));
        }
        std::fs::rename(&partial, &target).map_err(|e| e.to_string())?;
        progress(done, total);
    }
    first.ok_or_else(|| "nothing to download".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shard_of_a_split_model_is_named() {
        assert_eq!(
            shards("Q4/Model-Q4_K_M-00001-of-00003.gguf"),
            vec!["Q4/Model-Q4_K_M-00001-of-00003.gguf", "Q4/Model-Q4_K_M-00002-of-00003.gguf", "Q4/Model-Q4_K_M-00003-of-00003.gguf"]
        );
        assert_eq!(shards("Qwen3.8-27B-UD-Q4_K_XL.gguf"), vec!["Qwen3.8-27B-UD-Q4_K_XL.gguf"]);
    }

    /// A real, tiny model (1 MB) from Hugging Face: downloaded, checked, then cut and resumed.
    #[tokio::test]
    #[ignore]
    async fn a_real_model_is_downloaded_checked_and_resumed() {
        let dir = tempfile::tempdir().unwrap();
        let repo = "ggml-org/models-moved";
        let path = download(repo, "tinyllamas/stories260K.gguf", dir.path(), &|_, _| {}).await.unwrap();
        assert_eq!(path.metadata().unwrap().len(), 1_185_376);
        // Cut in the middle: the rest only is fetched, and the checksum still holds.
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(path.with_file_name("stories260K.gguf.partial"), &bytes[..500_000]).unwrap();
        let again = download(repo, "tinyllamas/stories260K.gguf", dir.path(), &|_, _| {}).await.unwrap();
        assert_eq!(std::fs::read(&again).unwrap(), bytes);
    }
}
