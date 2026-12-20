use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub model: String,
    pub context_length: usize,
    pub response_tokens: usize,
    pub temperature: f32,
    pub keep_alive_seconds: u32,
    pub cpu_only: bool,
    pub gpu_layers: Option<u32>,
    pub cpu_threads: Option<u32>,
    pub base_url: String,
    pub internet: crate::internet::Settings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            model: "qwen3.5:4b".into(),
            context_length: 4096,
            response_tokens: 768,
            temperature: 0.4,
            keep_alive_seconds: 1800,
            cpu_only: false,
            gpu_layers: None,
            cpu_threads: None,
            base_url: "http://127.0.0.1:11434".into(),
            internet: Default::default(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let config = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| error.to_string())?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error.to_string()),
        };
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err("Unsupported configuration version. Expected version 1.".into());
        }
        if !(2048..=8192).contains(&self.context_length)
            || !(32..=self.context_length / 2).contains(&self.response_tokens)
            || !(0.0..=1.0).contains(&self.temperature)
            || self.keep_alive_seconds > 3600
            || self.gpu_layers.is_some_and(|layers| layers > 256)
            || self
                .cpu_threads
                .is_some_and(|threads| !(1..=32).contains(&threads))
        {
            return Err("Generation limits are outside the supported range.".into());
        }
        let url = reqwest::Url::parse(&self.base_url).map_err(|_| "Invalid Ollama URL.")?;
        if url.scheme() != "http"
            || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return Err("Use a numeric loopback Ollama URL without credentials or a path.".into());
        }
        self.internet.validate()?;
        self.validate_model(&self.model)
    }

    pub fn validate_model(&self, model: &str) -> Result<(), String> {
        if model.is_empty()
            || model.len() > 128
            || model.starts_with('-')
            || model.ends_with("-cloud")
            || model.ends_with(":cloud")
            || !model
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_:./".contains(&byte))
        {
            return Err("Select a valid local model name.".into());
        }
        Ok(())
    }
}
