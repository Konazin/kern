//! Servers of models that the person opened outside Kern, on this computer or on another one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::{fs, io, thread};

use kern_llm::{Endpoint, Error, HttpBackend};

const FILE: &str = "endpoints";

/// Where the usual programs answer when nobody changes the port.
pub const USUAL: [(&str, &str); 4] = [
    ("llama-server", "127.0.0.1:8080"),
    ("Unsloth Studio", "127.0.0.1:8888"),
    ("Ollama", "127.0.0.1:11434"),
    ("LM Studio", "127.0.0.1:1234"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Asking,
    Ready(Vec<String>),
    /// It wants a key, or does not like this one.
    Locked,
    Silent,
}

#[derive(Clone)]
pub struct Known {
    pub url: String,
    key: Option<String>,
    pub state: State,
}

pub struct Endpoints {
    file: PathBuf,
    list: Arc<Mutex<Vec<Known>>>,
    /// Moves each time that an answer arrives.
    news: Arc<AtomicUsize>,
}

impl Endpoints {
    pub fn new(data: &Path) -> Self {
        let file = data.join(FILE);
        let text = fs::read_to_string(&file).unwrap_or_default();
        let known = |line: &str| {
            let (url, key) = line.split_once('\t').unwrap_or((line, ""));
            Known { url: url.into(), key: (!key.is_empty()).then(|| key.into()), state: State::Asking }
        };
        let list = text.lines().filter(|line| !line.is_empty()).map(known).collect();
        Self { file, list: Arc::new(Mutex::new(list)), news: Arc::default() }
    }

    pub fn list(&self) -> Vec<Known> {
        self.list.lock().unwrap().clone()
    }

    pub fn news(&self) -> usize {
        self.news.load(Ordering::Relaxed)
    }

    pub fn endpoint(&self, url: &str, model: &str) -> Endpoint {
        let list = self.list.lock().unwrap();
        let key = list.iter().find(|known| known.url == url).and_then(|known| known.key.clone());
        Endpoint { url: url.into(), key, model: Some(model.into()) }
    }

    /// Asks every server which models it has. The answers arrive later, each at its time.
    pub fn ask(&self) {
        for known in self.list.lock().unwrap().iter() {
            let (list, news, known) = (self.list.clone(), self.news.clone(), known.clone());
            thread::spawn(move || {
                let endpoint = Endpoint { url: known.url.clone(), key: known.key.clone(), model: None };
                let state = match HttpBackend::at(endpoint).models() {
                    Ok(models) => State::Ready(models),
                    Err(Error::Server { status: 401 | 403, .. }) => State::Locked,
                    Err(_) => State::Silent,
                };
                let mut list = list.lock().unwrap();
                // The person may have changed the key while an old question was on its way.
                if let Some(now) = list.iter_mut().find(|now| now.url == known.url && now.key == known.key) {
                    now.state = state;
                    news.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    }

    /// Remembers a server and asks for its models. A new key takes the place of the old one.
    pub fn add(&self, url: &str, key: Option<&str>) -> io::Result<()> {
        let mut list = self.list.lock().unwrap();
        let place = list.iter().position(|known| known.url == url).unwrap_or_else(|| {
            list.push(Known { url: url.into(), key: None, state: State::Asking });
            list.len() - 1
        });
        if key.is_some() {
            list[place].key = key.map(Into::into);
        }
        list[place].state = State::Asking;
        let saved = self.save(&list);
        drop(list);
        self.ask();
        saved
    }

    pub fn forget(&self, url: &str) -> io::Result<()> {
        let mut list = self.list.lock().unwrap();
        list.retain(|known| known.url != url);
        self.save(&list)
    }

    fn save(&self, list: &[Known]) -> io::Result<()> {
        let line = |known: &Known| format!("{}\t{}\n", known.url, known.key.as_deref().unwrap_or_default());
        write_private(&self.file, &list.iter().map(line).collect::<String>())
    }
}

/// The keys are nobody else's business.
fn write_private(file: &Path, text: &str) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    io::Write::write_all(&mut options.open(file)?, text.as_bytes())
}

/// The address and the key in what the person wrote: `127.0.0.1:8080`, or `http://pc:8888/v1 sk-123`.
/// `None` when it is not an address, and also with `https`, which Kern does not speak.
pub fn read(text: &str) -> Option<(String, Option<&str>)> {
    let mut words = text.split_whitespace();
    let (address, key) = (words.next()?, words.next());
    let address = address.strip_prefix("http://").unwrap_or(address).trim_end_matches('/');
    let address = address.strip_suffix("/v1").unwrap_or(address);
    let address = match address.parse::<u16>() {
        Ok(port) => format!("127.0.0.1:{port}"),
        Err(_) => address.into(),
    };
    let (host, port) = address.split('/').next()?.rsplit_once(':')?;
    let named = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || "-._:[]".contains(c));
    (named && port.parse::<u16>().is_ok() && words.next().is_none()).then(|| (format!("http://{address}"), key))
}

/// The address without what is always the same.
pub fn shown(url: &str) -> &str {
    url.strip_prefix("http://").unwrap_or(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_can_be_written_in_many_ways() {
        let url = |text| read(text).map(|(url, _)| url);
        for text in ["127.0.0.1:8080", "8080", "http://127.0.0.1:8080/", "127.0.0.1:8080/v1", " 127.0.0.1:8080/v1/ "] {
            assert_eq!(url(text).as_deref(), Some("http://127.0.0.1:8080"), "{text}");
        }
        assert_eq!(url("pc-da-sala:1234/api").as_deref(), Some("http://pc-da-sala:1234/api"));
        assert_eq!(read("8888 sk-1"), Some(("http://127.0.0.1:8888".into(), Some("sk-1"))));
        for text in ["", "qwen", "qwen3.5:4b", "https://x.com:443", "a b c", ":80", "x:99999"] {
            assert_eq!(url(text), None, "{text}");
        }
    }

    #[test]
    fn servers_and_keys_are_remembered_in_a_file_of_the_person() {
        let data = tempfile::tempdir().unwrap();
        let open = || Endpoints::new(data.path());
        open().add("http://127.0.0.1:9", Some("k")).unwrap();
        open().add("http://127.0.0.1:9", None).unwrap();
        assert_eq!(open().endpoint("http://127.0.0.1:9", "m").key.as_deref(), Some("k"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(data.path().join(FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        open().forget("http://127.0.0.1:9").unwrap();
        assert!(open().list().is_empty());
    }
}
