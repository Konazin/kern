//! Reads what a GGUF file says about its model. Only the first kilobytes are read, never the weights.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};

/// Longer texts are not what we look for, or the file is damaged.
const LONGEST_TEXT: u64 = 1 << 20;
const MOST_ENTRIES: u64 = 100_000;
/// For models that do not say how their memory works. Higher than most small ones need.
const USUAL_CACHE: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct ModelFile {
    pub path: PathBuf,
    /// Of all parts, when the model is split.
    pub size: u64,
    /// Every name the file gives to the model and to the one it came from, in lower case.
    pub names: String,
    /// Longest context it was trained for.
    pub context: usize,
    /// Memory that each token of context takes, in bytes.
    pub cache: u64,
}

impl ModelFile {
    /// `None` for anything that is not a model to talk to: images, vision add-ons, embeddings, later parts.
    pub fn read(path: &Path) -> Option<Self> {
        let stem = path.file_stem()?.to_str()?.to_string();
        let part = part(&stem);
        if part.is_some_and(|(_, number, _)| number != 1) {
            return None;
        }
        let facts = facts(&mut BufReader::new(File::open(path).ok()?)).ok()?;
        let architecture = facts.text("general.architecture")?;
        let own = |key: &str| format!("{architecture}.{key}");
        let context = facts.number(&own("context_length"))? as usize;
        if facts.0.contains_key(&own("pooling_type")) || facts.text("general.type").is_some_and(|kind| kind != "model")
        {
            return None;
        }
        let size = match part {
            Some((name, _, count)) => (1..=count)
                .map(|number| fs::metadata(path.with_file_name(format!("{name}-{number:05}-of-{count:05}.gguf"))))
                .map(|info| info.map(|info| info.len()))
                .sum::<io::Result<u64>>()
                .ok()?,
            None => fs::metadata(path).ok()?.len(),
        };
        let names = ["general.name", "general.basename", "general.size_label", "general.base_model.0.name"];
        let names = names.iter().filter_map(|key| facts.text(key)).chain([stem.as_str()]).collect::<Vec<_>>();
        Some(Self {
            path: path.into(),
            size,
            names: names.join(" ").to_lowercase(),
            context,
            cache: facts.cache(architecture).unwrap_or(USUAL_CACHE),
        })
    }

    pub fn name(&self) -> String {
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        part(&stem).map_or(stem.as_ref(), |(name, ..)| name).to_string()
    }
}

/// Splits `model-00001-of-00002` into its name, number and count.
fn part(stem: &str) -> Option<(&str, u32, u32)> {
    let (rest, count) = stem.rsplit_once("-of-")?;
    let (name, number) = rest.rsplit_once('-')?;
    (number.len() == 5 && count.len() == 5).then_some(())?;
    Some((name, number.parse().ok()?, count.parse().ok()?))
}

enum Fact {
    Number(u64),
    /// Of a list, only what it adds up to matters here.
    Sum(u64),
    Text(String),
}

struct Facts(HashMap<String, Fact>);

impl Facts {
    fn number(&self, key: &str) -> Option<u64> {
        match self.0.get(key)? {
            Fact::Number(number) => Some(*number),
            _ => None,
        }
    }

    fn text(&self, key: &str) -> Option<&str> {
        match self.0.get(key)? {
            Fact::Text(text) => Some(text),
            _ => None,
        }
    }

    /// Bytes per token: a key and a value of 16 bits each, for every head of every layer.
    fn cache(&self, architecture: &str) -> Option<u64> {
        let own = |key: &str| format!("{architecture}.{key}");
        let heads = self.number(&own("attention.head_count"))?.max(1);
        let usual = self.number(&own("embedding_length"))? / heads;
        let length = |key: &str| self.number(&own(key)).unwrap_or(usual);
        let kept = match self.0.get(&own("attention.head_count_kv")) {
            Some(Fact::Sum(all)) => *all,
            Some(Fact::Number(each)) => each * self.number(&own("block_count"))?,
            _ => heads * self.number(&own("block_count"))?,
        };
        // In mixed models only one layer in every few keeps the whole context.
        let interval = self.number(&own("full_attention_interval")).unwrap_or(1).max(1);
        Some(kept * (length("attention.key_length") + length("attention.value_length")) * 2 / interval)
    }
}

fn facts(file: &mut impl Read) -> io::Result<Facts> {
    let broken = || io::Error::from(io::ErrorKind::InvalidData);
    let mut magic = [0; 4];
    file.read_exact(&mut magic)?;
    let version = u32::from_le_bytes(take(file)?);
    if &magic != b"GGUF" || !(2..=3).contains(&version) {
        return Err(broken());
    }
    let _tensors = u64::from_le_bytes(take(file)?);
    let entries = u64::from_le_bytes(take(file)?);
    if entries > MOST_ENTRIES {
        return Err(broken());
    }
    let mut facts = HashMap::new();
    for _ in 0..entries {
        let key = text(file)?;
        // The vocabulary is most of the header, and what we want comes before it.
        if key == "tokenizer.ggml.tokens" {
            break;
        }
        let kind = u32::from_le_bytes(take(file)?);
        let fact = if kind == 9 {
            let kind = u32::from_le_bytes(take(file)?);
            let count = u64::from_le_bytes(take(file)?);
            if count > MOST_ENTRIES {
                return Err(broken());
            }
            let mut sum = 0u64;
            for _ in 0..count {
                if let Fact::Number(number) = value(file, kind)? {
                    sum = sum.saturating_add(number);
                }
            }
            Fact::Sum(sum)
        } else {
            value(file, kind)?
        };
        facts.insert(key, fact);
    }
    Ok(Facts(facts))
}

fn value(file: &mut impl Read, kind: u32) -> io::Result<Fact> {
    Ok(Fact::Number(match kind {
        0 | 1 | 7 => take::<1>(file)?[0].into(),
        2 | 3 => u16::from_le_bytes(take(file)?).into(),
        4 | 5 => u32::from_le_bytes(take(file)?).into(),
        // Nothing we use is a fraction, but its bytes must be skipped.
        6 => take::<4>(file).map(|_| 0)?,
        8 => return Ok(Fact::Text(text(file)?)),
        10 | 11 => u64::from_le_bytes(take(file)?),
        12 => take::<8>(file).map(|_| 0)?,
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }))
}

fn text(file: &mut impl Read) -> io::Result<String> {
    let length = u64::from_le_bytes(take(file)?);
    if length > LONGEST_TEXT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; length as usize];
    file.read_exact(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn take<const N: usize>(file: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_text(out: &mut Vec<u8>, text: &str) {
        out.extend((text.len() as u64).to_le_bytes());
        out.extend(text.as_bytes());
    }

    /// A header like the ones llama.cpp writes, followed by `padding` bytes in place of the weights.
    fn gguf(texts: &[(&str, &str)], numbers: &[(&str, u32)], padding: usize) -> Vec<u8> {
        let mut out = b"GGUF".to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend(0u64.to_le_bytes());
        out.extend((texts.len() as u64 + numbers.len() as u64 + 1).to_le_bytes());
        for (key, value) in texts {
            put_text(&mut out, key);
            out.extend(8u32.to_le_bytes());
            put_text(&mut out, value);
        }
        for (key, value) in numbers {
            put_text(&mut out, key);
            out.extend(4u32.to_le_bytes());
            out.extend(value.to_le_bytes());
        }
        put_text(&mut out, "tokenizer.ggml.tokens");
        out.resize(out.len() + padding, 0);
        out
    }

    const QWEN: [(&str, u32); 7] = [
        ("qwen35.context_length", 262_144),
        ("qwen35.block_count", 32),
        ("qwen35.embedding_length", 2560),
        ("qwen35.attention.head_count", 16),
        ("qwen35.attention.head_count_kv", 4),
        ("qwen35.attention.key_length", 256),
        ("qwen35.attention.value_length", 256),
    ];

    #[test]
    fn reads_the_name_size_and_memory_of_a_model() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("meu-modelo.gguf");
        let names = [("general.architecture", "qwen35"), ("general.base_model.0.name", "Qwen3.5 4B")];
        let mut numbers = QWEN.to_vec();
        numbers.push(("qwen35.full_attention_interval", 4));
        let bytes = gguf(&names, &numbers, 1000);
        fs::write(&path, &bytes).unwrap();
        let model = ModelFile::read(&path).unwrap();
        assert_eq!((model.size, model.context), (bytes.len() as u64, 262_144));
        assert_eq!(model.cache, 32 * 1024);
        assert_eq!((model.name().as_str(), model.names.as_str()), ("meu-modelo", "qwen3.5 4b meu-modelo"));
    }

    #[test]
    fn split_models_count_once_with_every_part() {
        let folder = tempfile::tempdir().unwrap();
        let part = |n: u32| folder.path().join(format!("m-0000{n}-of-00002.gguf"));
        let first = gguf(&[("general.architecture", "qwen35")], &QWEN, 0);
        fs::write(part(1), &first).unwrap();
        assert!(ModelFile::read(&part(1)).is_none(), "a part is still missing");
        fs::write(part(2), [0; 500]).unwrap();
        let model = ModelFile::read(&part(1)).unwrap();
        assert_eq!((model.size, model.name().as_str()), (first.len() as u64 + 500, "m"));
        assert!(ModelFile::read(&part(2)).is_none());
    }

    #[test]
    fn what_is_not_a_chat_model_is_ignored() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("x.gguf");
        let refused = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            ModelFile::read(&path).is_none()
        };
        assert!(refused(&gguf(&[("general.architecture", "lumina2")], &[], 0)));
        assert!(refused(&gguf(&[("general.architecture", "qwen35"), ("general.type", "mmproj")], &QWEN, 0)));
        assert!(refused(b"GGUF\x03\0\0\0"));
        assert!(refused(b"<html>nope</html>"));
    }
}
