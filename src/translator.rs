//! Fast translation & TTS client backed by OS-native TLS, adaptive payload sizing, and an O(1)-feel LRU cache.

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::cleaner::looks_like_vietnamese;
use crate::offline::{is_offline_pack_installed, OfflineBridge};
use crate::platform::percent_encode;

const MAX_CACHE_ENTRIES: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictEntry {
    pub pos: String,
    pub meanings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslationResult {
    pub original_text: String,
    pub translated_text: String,
    pub source_lang: String,
    pub target_lang: String,
    pub phonetic: Option<String>,
    pub dict: Vec<DictEntry>,
    pub elapsed_ms: u64,
    pub from_cache: bool,
    #[serde(default)]
    pub is_offline: bool,
}

pub struct Translator {
    agent: ureq::Agent,
    cache: Mutex<VecDeque<(String, TranslationResult)>>,
    pub offline: OfflineBridge,
}

impl Translator {
    pub fn new() -> Self {
        let mut builder = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(2500))
            .timeout_read(Duration::from_millis(4500))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36");

        if let Ok(tls) = native_tls::TlsConnector::new() {
            builder = builder.tls_connector(Arc::new(tls));
        }

        Self {
            agent: builder.build(),
            cache: Mutex::new(VecDeque::with_capacity(MAX_CACHE_ENTRIES)),
            offline: OfflineBridge::new(),
        }
    }

    fn resolve_target_and_key(
        trimmed: &str,
        force_target: Option<&str>,
        prefer_offline: bool,
    ) -> (String, String) {
        let target_lang = match force_target {
            Some(t) if !t.is_empty() => t.to_string(),
            _ if looks_like_vietnamese(trimmed) => "en".to_string(),
            _ => "vi".to_string(),
        };
        let mode_tag = if prefer_offline { "off" } else { "on" };
        // Case-insensitive cache key for single words ("Resilient" == "resilient")
        let normalized_text = if !trimmed.contains(' ') && trimmed.len() <= 36 {
            trimmed.to_lowercase()
        } else {
            trimmed.to_string()
        };
        let key = format!("{}::{}::{}", mode_tag, target_lang, normalized_text);
        (target_lang, key)
    }

    /// Instant non-blocking cache lookup so UI can render cached translations in 0ms without flashing "Đang dịch...".
    pub fn get_cached(
        &self,
        text: &str,
        force_target: Option<&str>,
        prefer_offline: bool,
    ) -> Option<TranslationResult> {
        let trimmed: String = text.trim().chars().take(4500).collect();
        if trimmed.is_empty() {
            return None;
        }
        let (_, cache_key) = Self::resolve_target_and_key(&trimmed, force_target, prefer_offline);
        let mut guard = self.cache.lock().ok()?;
        let pos = guard.iter().position(|(k, _)| k == &cache_key)?;
        let (k, mut val) = guard.remove(pos)?;
        val.original_text = trimmed;
        val.from_cache = true;
        val.elapsed_ms = 0;
        guard.push_front((k, val.clone()));
        Some(val)
    }

    pub fn translate(
        &self,
        text: &str,
        force_target: Option<&str>,
        prefer_offline: bool,
    ) -> Result<TranslationResult, String> {
        let trimmed: String = text.trim().chars().take(4500).collect();
        if trimmed.is_empty() {
            return Err("Văn bản trống".to_string());
        }

        if let Some(hit) = self.get_cached(&trimmed, force_target, prefer_offline) {
            return Ok(hit);
        }

        let (target_lang, cache_key) =
            Self::resolve_target_and_key(&trimmed, force_target, prefer_offline);

        let res = if prefer_offline {
            self.offline.translate(&trimmed, &target_lang)?
        } else {
            let start = Instant::now();
            match self
                .query_google("gtx", &trimmed, &target_lang, force_target.is_none())
                .or_else(|_| {
                    self.query_google(
                        "dict-chrome-ex",
                        &trimmed,
                        &target_lang,
                        force_target.is_none(),
                    )
                }) {
                Ok(mut online_res) => {
                    online_res.elapsed_ms = start.elapsed().as_millis() as u64;
                    online_res.from_cache = false;
                    online_res.is_offline = false;
                    online_res
                }
                Err(net_err) => {
                    if is_offline_pack_installed() {
                        self.offline.translate(&trimmed, &target_lang)?
                    } else {
                        return Err(net_err);
                    }
                }
            }
        };

        if let Ok(mut guard) = self.cache.lock() {
            if guard.len() >= MAX_CACHE_ENTRIES {
                guard.pop_back();
            }
            guard.push_front((cache_key, res.clone()));
        }

        Ok(res)
    }

    fn query_google(
        &self,
        client: &str,
        text: &str,
        target_lang: &str,
        allow_auto_flip: bool,
    ) -> Result<TranslationResult, String> {
        // Request dictionary (`dt=bd`) & romanization (`dt=rm`) only for single words / short phrases;
        // omit them on full sentences/paragraphs for smaller JSON payload and lower latency.
        let is_short_lookup = text.len() <= 48 && text.split_whitespace().count() <= 4;
        let dt_params = if is_short_lookup {
            "dt=t&dt=bd&dt=rm"
        } else {
            "dt=t"
        };

        let url = format!(
            "https://translate.googleapis.com/translate_a/single?client={}&sl=auto&tl={}&hl=vi&{}&dj=1&q={}",
            client,
            target_lang,
            dt_params,
            percent_encode(text)
        );

        let resp = self
            .agent
            .get(&url)
            .call()
            .map_err(|e| format!("Lỗi kết nối mạng: {}", e))?;

        let root: Value = resp
            .into_json()
            .map_err(|e| format!("Lỗi đọc dữ liệu dịch: {}", e))?;

        let mut translated = String::new();
        let mut phonetic: Option<String> = None;

        if let Some(sentences) = root.get("sentences").and_then(Value::as_array) {
            for item in sentences {
                if let Some(t) = item.get("trans").and_then(Value::as_str) {
                    translated.push_str(t);
                }
                if is_short_lookup && phonetic.is_none() {
                    if let Some(p) = item.get("src_translit").and_then(Value::as_str) {
                        let p_trim = p.trim();
                        if !p_trim.is_empty() {
                            phonetic = Some(p_trim.to_string());
                        }
                    }
                }
            }
        }

        let detected_src = root
            .get("src")
            .and_then(Value::as_str)
            .unwrap_or("en")
            .to_string();

        if allow_auto_flip && detected_src.eq_ignore_ascii_case(target_lang) && target_lang == "vi"
        {
            return self.query_google(client, text, "en", false);
        }

        let mut dict = Vec::new();
        if is_short_lookup {
            if let Some(dict_arr) = root.get("dict").and_then(Value::as_array) {
                for entry in dict_arr.iter().take(3) {
                    let pos = entry
                        .get("pos")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();

                    let meanings: Vec<String> = entry
                        .get("terms")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .take(5)
                                .map(ToOwned::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();

                    if !meanings.is_empty() {
                        dict.push(DictEntry { pos, meanings });
                    }
                }
            }
        }

        let final_trans = translated.trim().to_string();
        if final_trans.is_empty() {
            return Err("Không nhận được nội dung dịch".to_string());
        }

        Ok(TranslationResult {
            original_text: text.to_string(),
            translated_text: final_trans,
            source_lang: detected_src,
            target_lang: target_lang.to_string(),
            phonetic,
            dict,
            elapsed_ms: 0,
            from_cache: false,
            is_offline: false,
        })
    }

    pub fn fetch_tts_data_uri(&self, text: &str, lang: &str) -> Result<String, String> {
        let snippet: String = text.trim().chars().take(200).collect();
        if snippet.is_empty() {
            return Err("Empty TTS text".to_string());
        }
        let tl = if lang.trim().is_empty() {
            "en"
        } else {
            lang.trim()
        };
        let url = format!(
            "https://translate.googleapis.com/translate_tts?ie=UTF-8&client=tw-ob&tl={}&q={}",
            percent_encode(tl),
            percent_encode(&snippet)
        );

        let resp = self.agent.get(&url).call().map_err(|e| e.to_string())?;
        let mut bytes = Vec::with_capacity(16_384);
        resp.into_reader()
            .take(512 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;

        if bytes.is_empty() {
            return Err("Empty audio response".to_string());
        }

        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(format!("data:audio/mpeg;base64,{}", b64))
    }
}
