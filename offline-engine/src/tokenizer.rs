//! Pure-Rust SentencePiece Unigram Viterbi Tokenizer & Metaspace Decoder for MarianMT `tokenizer.json`.

use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

pub struct MarianUnigramTokenizer {
    id_to_piece: Vec<String>,
    piece_to_id_score: HashMap<String, (i64, f64)>,
    max_piece_bytes: usize,
    pub unk_id: i64,
    pub eos_id: i64,
    pub vie_prefix_id: Option<i64>,
}

impl MarianUnigramTokenizer {
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
        let root: Value = serde_json::from_str(&raw)
            .map_err(|e| format!("Invalid JSON in {}: {}", path.display(), e))?;

        let vocab_arr = root
            .get("model")
            .and_then(|m| m.get("vocab"))
            .and_then(Value::as_array)
            .ok_or_else(|| "Missing model.vocab in tokenizer.json".to_string())?;

        let mut id_to_piece = Vec::with_capacity(vocab_arr.len());
        let mut piece_to_id_score = HashMap::with_capacity(vocab_arr.len());
        let mut max_piece_bytes = 1usize;
        let mut vie_prefix_id = None;

        for (idx, item) in vocab_arr.iter().enumerate() {
            let pair = item
                .as_array()
                .ok_or_else(|| "Malformed vocab entry".to_string())?;
            let piece = pair
                .first()
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let score = pair.get(1).and_then(Value::as_f64).unwrap_or(-20.0);

            if piece == ">>vie<<" {
                vie_prefix_id = Some(idx as i64);
            }
            if piece.len() > max_piece_bytes {
                max_piece_bytes = piece.len();
            }

            id_to_piece.push(piece.clone());
            piece_to_id_score.insert(piece, (idx as i64, score));
        }

        Ok(Self {
            id_to_piece,
            piece_to_id_score,
            max_piece_bytes,
            unk_id: 1,
            eos_id: 0,
            vie_prefix_id,
        })
    }

    /// Encodes a single sentence into MarianMT input token IDs (with optional `>>vie<<` prefix and trailing `</s>`).
    pub fn encode(&self, text: &str, add_vie_prefix: bool, max_tokens: usize) -> Vec<i64> {
        let mut ids = Vec::with_capacity(32);
        if add_vie_prefix {
            if let Some(pid) = self.vie_prefix_id {
                ids.push(pid);
            }
        }

        // Pre-tokenizer: WhitespaceSplit + Metaspace ('▁' prefix on each whitespace-delimited word)
        for word in text.split_whitespace() {
            let mut meta = String::with_capacity(word.len() + 3);
            meta.push('▁');
            meta.push_str(word);
            self.viterbi_segment(&meta, &mut ids);
            if ids.len() >= max_tokens.saturating_sub(1) {
                ids.truncate(max_tokens.saturating_sub(1));
                break;
            }
        }

        ids.push(self.eos_id);
        ids
    }

    fn viterbi_segment(&self, word: &str, out_ids: &mut Vec<i64>) {
        let n = word.len();
        if n == 0 {
            return;
        }

        // Collect valid UTF-8 byte offsets
        let mut boundaries: Vec<usize> = word.char_indices().map(|(i, _)| i).collect();
        boundaries.push(n);
        let m = boundaries.len(); // number of boundary positions

        let mut best_score = vec![f64::NEG_INFINITY; m];
        let mut best_prev = vec![0usize; m];
        let mut best_id = vec![self.unk_id; m];
        best_score[0] = 0.0;

        for i in 0..(m - 1) {
            if best_score[i].is_infinite() {
                continue;
            }
            let start_byte = boundaries[i];
            let mut matched_any = false;

            for j in (i + 1)..m {
                let end_byte = boundaries[j];
                if end_byte - start_byte > self.max_piece_bytes {
                    break;
                }
                let slice = &word[start_byte..end_byte];
                if let Some(&(tok_id, score)) = self.piece_to_id_score.get(slice) {
                    matched_any = true;
                    let cand = best_score[i] + score;
                    if cand > best_score[j] {
                        best_score[j] = cand;
                        best_prev[j] = i;
                        best_id[j] = tok_id;
                    }
                }
            }

            // Single-character UNK fallback if no vocabulary piece starts at `start_byte`
            if !matched_any {
                let cand = best_score[i] - 25.0;
                if cand > best_score[i + 1] {
                    best_score[i + 1] = cand;
                    best_prev[i + 1] = i;
                    best_id[i + 1] = self.unk_id;
                }
            }
        }

        // Backtrack optimal token IDs
        let mut rev_tokens = Vec::new();
        let mut cur = m - 1;
        while cur > 0 {
            rev_tokens.push(best_id[cur]);
            cur = best_prev[cur];
        }
        rev_tokens.reverse();
        out_ids.extend(rev_tokens);
    }

    pub fn decode(&self, ids: &[i64], pad_token_id: i64) -> String {
        let mut out = String::new();
        for &id in ids {
            if id == self.eos_id || id == self.unk_id || id == pad_token_id || id < 0 {
                continue;
            }
            if let Some(piece) = self.id_to_piece.get(id as usize) {
                if piece.starts_with(">>") && piece.ends_with("<<") {
                    continue;
                }
                out.push_str(piece);
            }
        }
        out.replace('▁', " ").trim().to_string()
    }
}

/// Splits multi-sentence text into clean sentence chunks while preserving paragraph breaks (`\n`).
pub fn split_paragraphs_and_sentences(text: &str) -> Vec<(String, bool)> {
    let mut chunks = Vec::new();
    let lines: Vec<&str> = text.lines().collect();

    for (line_idx, raw_line) in lines.iter().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }

        let mut current = String::new();
        let mut chars = line.chars().peekable();
        while let Some(ch) = chars.next() {
            current.push(ch);
            if matches!(ch, '.' | '!' | '?') {
                let next_is_space = chars.peek().is_none_or(|c| c.is_whitespace());
                if next_is_space && current.chars().count() >= 12 {
                    chunks.push((current.trim().to_string(), false));
                    current.clear();
                }
            }
        }

        let rem = current.trim();
        if !rem.is_empty() {
            let is_end_of_line = line_idx + 1 < lines.len();
            chunks.push((rem.to_string(), is_end_of_line));
        } else if let Some(last) = chunks.last_mut() {
            if line_idx + 1 < lines.len() {
                last.1 = true;
            }
        }
    }

    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_sentences_and_preserves_line_breaks() {
        let chunks = split_paragraphs_and_sentences(
            "First sentence is clear. Second sentence follows!\nNew paragraph here.",
        );
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0], ("First sentence is clear.".to_string(), false));
        assert_eq!(chunks[1], ("Second sentence follows!".to_string(), true));
        assert_eq!(chunks[2], ("New paragraph here.".to_string(), false));
    }
}
