//! Standalone JSON-lines offline NMT worker (`qtvn-offline`) powered by ONNX Runtime (`ort`).

mod tokenizer;

use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::tokenizer::{split_paragraphs_and_sentences, MarianUnigramTokenizer};

#[derive(Deserialize)]
struct TranslateReq {
    text: String,
    target: String, // "vi" or "en"
}

#[derive(Serialize)]
struct TranslateResp {
    ok: bool,
    translated_text: String,
    source_lang: String,
    target_lang: String,
    elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

struct MarianDirection {
    encoder: Session,
    decoder: Session,
    tokenizer: MarianUnigramTokenizer,
    pad_token_id: i64,
    decoder_start_token_id: i64,
    eos_token_id: i64,
    require_vie_prefix: bool,
}

impl MarianDirection {
    fn load(env: &Environment, dir: &Path, require_vie_prefix: bool) -> Result<Self, String> {
        let cfg_path = dir.join("config.json");
        let cfg_raw = fs::read_to_string(&cfg_path)
            .map_err(|e| format!("Missing {}: {}", cfg_path.display(), e))?;
        let cfg: Value = serde_json::from_str(&cfg_raw).map_err(|e| e.to_string())?;

        let pad_token_id = cfg
            .get("pad_token_id")
            .and_then(Value::as_i64)
            .unwrap_or(53684);
        let decoder_start_token_id = cfg
            .get("decoder_start_token_id")
            .and_then(Value::as_i64)
            .unwrap_or(pad_token_id);
        let eos_token_id = cfg.get("eos_token_id").and_then(Value::as_i64).unwrap_or(0);

        let tokenizer = MarianUnigramTokenizer::from_file(&dir.join("tokenizer.json"))?;

        let enc_path = dir.join("encoder_model_quantized.onnx");
        let dec_path = dir.join("decoder_model_quantized.onnx");

        // 2 intra-op threads with memory_pattern enabled avoids thread-barrier contention on batch=1 decoding
        let encoder = Session::builder(env)
            .map_err(|e| e.to_string())?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| e.to_string())?
            .with_intra_threads(2)
            .map_err(|e| e.to_string())?
            .commit_from_file(&enc_path)
            .map_err(|e| format!("Failed loading encoder {}: {}", enc_path.display(), e))?;

        let decoder = Session::builder(env)
            .map_err(|e| e.to_string())?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| e.to_string())?
            .with_intra_threads(2)
            .map_err(|e| e.to_string())?
            .commit_from_file(&dec_path)
            .map_err(|e| format!("Failed loading decoder {}: {}", dec_path.display(), e))?;

        Ok(Self {
            encoder,
            decoder,
            tokenizer,
            pad_token_id,
            decoder_start_token_id,
            eos_token_id,
            require_vie_prefix,
        })
    }

    fn translate_sentence(&mut self, sentence: &str) -> Result<String, String> {
        let input_ids = self
            .tokenizer
            .encode(sentence, self.require_vie_prefix, 256);
        let src_len = input_ids.len();
        let attention_mask = vec![1_i64; src_len];

        let input_ids_tensor =
            Tensor::from_array(([1usize, src_len], input_ids.into_boxed_slice()))
                .map_err(|e| e.to_string())?;
        let enc_mask_tensor =
            Tensor::from_array(([1usize, src_len], attention_mask.into_boxed_slice()))
                .map_err(|e| e.to_string())?;

        // 1. Run Encoder once
        let (hidden_dim, enc_hidden_vec) = {
            let enc_outputs = self
                .encoder
                .run(ort::inputs![
                    "input_ids" => input_ids_tensor,
                    "attention_mask" => &enc_mask_tensor,
                ])
                .map_err(|e| format!("Encoder inference error: {}", e))?;

            let (shape, data) = enc_outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| e.to_string())?;
            if shape.len() != 3 {
                return Err("Unexpected encoder output rank".to_string());
            }
            (shape[2] as usize, data.to_vec())
        };

        // Hoist immutable encoder hidden-state tensor outside the autoregressive loop
        // to eliminate ~100 heap allocations & large memory copies per sentence!
        let enc_hidden_tensor = Tensor::from_array((
            [1usize, src_len, hidden_dim],
            enc_hidden_vec.into_boxed_slice(),
        ))
        .map_err(|e| e.to_string())?;

        // 2. Autoregressive Greedy Decoding (with immediate 3-gram loop guard)
        let max_new_tokens = (src_len * 2 + 16).min(200);
        let mut decoder_ids: Vec<i64> = Vec::with_capacity(max_new_tokens + 1);
        decoder_ids.push(self.decoder_start_token_id);

        for _ in 0..max_new_tokens {
            let dec_len = decoder_ids.len();

            let dec_input_tensor =
                Tensor::from_array(([1usize, dec_len], decoder_ids.clone().into_boxed_slice()))
                    .map_err(|e| e.to_string())?;

            let next_token = {
                let dec_outputs = self
                    .decoder
                    .run(ort::inputs![
                        "input_ids" => dec_input_tensor,
                        "encoder_attention_mask" => &enc_mask_tensor,
                        "encoder_hidden_states" => &enc_hidden_tensor,
                    ])
                    .map_err(|e| format!("Decoder inference error: {}", e))?;

                let (l_shape, logits) = dec_outputs[0]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| e.to_string())?;

                let vocab_size = l_shape[2] as usize;
                let last_step_offset = (dec_len - 1) * vocab_size;
                let step_logits = &logits[last_step_offset..last_step_offset + vocab_size];

                let prev_tok = *decoder_ids.last().unwrap_or(&-1);
                let prev2_tok = if dec_len >= 2 {
                    decoder_ids[dec_len - 2]
                } else {
                    -2
                };

                let mut best_idx = 0usize;
                let mut best_val = f32::NEG_INFINITY;
                for (idx, &val) in step_logits.iter().enumerate() {
                    let id64 = idx as i64;
                    if id64 == self.pad_token_id || (id64 == prev_tok && id64 == prev2_tok) {
                        continue;
                    }
                    if val > best_val {
                        best_val = val;
                        best_idx = idx;
                    }
                }
                best_idx as i64
            };

            if next_token == self.eos_token_id {
                break;
            }
            decoder_ids.push(next_token);
        }

        Ok(self.tokenizer.decode(&decoder_ids[1..], self.pad_token_id))
    }

    fn translate_text(&mut self, text: &str) -> Result<String, String> {
        let chunks = split_paragraphs_and_sentences(text);
        if chunks.is_empty() {
            return Ok(String::new());
        }

        let mut out = String::new();
        for (i, (sent, line_break_after)) in chunks.iter().enumerate() {
            let trans = self.translate_sentence(sent)?;
            out.push_str(&trans);
            if i + 1 < chunks.len() {
                if *line_break_after {
                    out.push('\n');
                } else {
                    out.push(' ');
                }
            }
        }
        Ok(out)
    }
}

fn resolve_models_root() -> PathBuf {
    let args: Vec<String> = env::args().collect();
    for i in 0..args.len() {
        if args[i] == "--models-dir" && i + 1 < args.len() {
            return PathBuf::from(&args[i + 1]);
        }
    }
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("models")
}

fn main() {
    let env = match ort::init().with_telemetry(false).build() {
        Ok(e) => e,
        Err(err) => {
            let _ = writeln!(
                io::stdout(),
                "{}",
                serde_json::to_string(&TranslateResp {
                    ok: false,
                    translated_text: String::new(),
                    source_lang: String::new(),
                    target_lang: String::new(),
                    elapsed_ms: 0,
                    error: Some(format!("ORT init error: {}", err)),
                })
                .unwrap_or_default()
            );
            return;
        }
    };

    let models_root = resolve_models_root();
    let mut en_vi_model: Option<MarianDirection> = None;
    let mut vi_en_model: Option<MarianDirection> = None;

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let Ok(raw_line) = line else {
            break;
        };
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "PING" {
            let _ = writeln!(stdout, "PONG");
            let _ = stdout.flush();
            continue;
        }
        if trimmed == "WARM" {
            if en_vi_model.is_none() {
                if let Ok(m) = MarianDirection::load(&env, &models_root.join("en-vi"), true) {
                    en_vi_model = Some(m);
                }
            }
            let _ = writeln!(stdout, "READY");
            let _ = stdout.flush();
            continue;
        }

        let start = Instant::now();
        let resp = match serde_json::from_str::<TranslateReq>(trimmed) {
            Ok(req) => {
                let target_vi = !req.target.eq_ignore_ascii_case("en");
                let (src_lang, tgt_lang) = if target_vi {
                    ("en", "vi")
                } else {
                    ("vi", "en")
                };

                let model_res = if target_vi {
                    if en_vi_model.is_none() {
                        match MarianDirection::load(&env, &models_root.join("en-vi"), true) {
                            Ok(m) => en_vi_model = Some(m),
                            Err(e) => {
                                let _ = write_json(
                                    &mut stdout,
                                    TranslateResp {
                                        ok: false,
                                        translated_text: String::new(),
                                        source_lang: src_lang.into(),
                                        target_lang: tgt_lang.into(),
                                        elapsed_ms: start.elapsed().as_millis() as u64,
                                        error: Some(e),
                                    },
                                );
                                continue;
                            }
                        }
                    }
                    en_vi_model.as_mut().unwrap().translate_text(&req.text)
                } else {
                    if vi_en_model.is_none() {
                        match MarianDirection::load(&env, &models_root.join("vi-en"), false) {
                            Ok(m) => vi_en_model = Some(m),
                            Err(e) => {
                                let _ = write_json(
                                    &mut stdout,
                                    TranslateResp {
                                        ok: false,
                                        translated_text: String::new(),
                                        source_lang: src_lang.into(),
                                        target_lang: tgt_lang.into(),
                                        elapsed_ms: start.elapsed().as_millis() as u64,
                                        error: Some(e),
                                    },
                                );
                                continue;
                            }
                        }
                    }
                    vi_en_model.as_mut().unwrap().translate_text(&req.text)
                };

                match model_res {
                    Ok(translated) => TranslateResp {
                        ok: true,
                        translated_text: translated,
                        source_lang: src_lang.into(),
                        target_lang: tgt_lang.into(),
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        error: None,
                    },
                    Err(e) => TranslateResp {
                        ok: false,
                        translated_text: String::new(),
                        source_lang: src_lang.into(),
                        target_lang: tgt_lang.into(),
                        elapsed_ms: start.elapsed().as_millis() as u64,
                        error: Some(e),
                    },
                }
            }
            Err(e) => TranslateResp {
                ok: false,
                translated_text: String::new(),
                source_lang: String::new(),
                target_lang: String::new(),
                elapsed_ms: 0,
                error: Some(format!("Invalid request JSON: {}", e)),
            },
        };

        let _ = write_json(&mut stdout, resp);
    }
}

fn write_json(stdout: &mut io::Stdout, resp: TranslateResp) -> io::Result<()> {
    let s = serde_json::to_string(&resp).unwrap_or_default();
    writeln!(stdout, "{}", s)?;
    stdout.flush()
}
