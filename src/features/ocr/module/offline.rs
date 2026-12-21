use std::path::{Path, PathBuf};

use ort::{
    environment::Environment,
    ep::{CPU, DirectML},
    session::{builder::GraphOptimizationLevel, Session},
    value::Tensor,
};

use super::tokenizer::SentencePieceTokenizer;
use super::TargetLang;

const MAX_SOURCE_TOKENS: usize = 256;
const MAX_DECODE_TOKENS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionBackend {
    DirectMl,
    Cpu,
}

impl ExecutionBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::DirectMl => "Offline · DML",
            Self::Cpu => "Offline · CPU",
        }
    }
}

/// Model folder name for a given target language (e.g. `opus-mt-en-vi`).
pub fn model_folder_name(lang: TargetLang) -> &'static str {
    match lang {
        TargetLang::Vi => "opus-mt-en-vi",
        TargetLang::En => "opus-mt-en-en",
        TargetLang::Ja => "opus-mt-en-ja",
        TargetLang::Zh => "opus-mt-en-zh",
    }
}

/// Resolves the model directory in priority order:
/// 1. `<exe_dir>/models/opus-mt-en-{lang}`
/// 2. `%LOCALAPPDATA%/dyi-lab/models/opus-mt-en-{lang}`
/// 3. `<cwd>/models/opus-mt-en-{lang}`
pub fn find_model_dir(lang: TargetLang) -> Option<PathBuf> {
    let folder = model_folder_name(lang);
    let mut candidates = Vec::with_capacity(3);

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("models").join(folder));
        }
    }
    candidates.push(crate::core::config::data_dir().join("models").join(folder));
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("models").join(folder));
    }

    candidates.into_iter().find(|p| has_model_files(p))
}

fn has_model_files(dir: &Path) -> bool {
    let fp16 = dir.join("encoder_model_fp16.onnx").exists()
        && dir.join("decoder_model_fp16.onnx").exists();
    let fp32 = dir.join("encoder_model.onnx").exists()
        && dir.join("decoder_model.onnx").exists();
    let vocab = dir.join("vocab.json").exists() || dir.join("source.spm").exists();
    (fp16 || fp32) && vocab
}

fn resolve_onnx_pair(dir: &Path) -> Result<(PathBuf, PathBuf), String> {
    let enc_fp16 = dir.join("encoder_model_fp16.onnx");
    let dec_fp16 = dir.join("decoder_model_fp16.onnx");
    if enc_fp16.exists() && dec_fp16.exists() {
        return Ok((enc_fp16, dec_fp16));
    }
    let enc = dir.join("encoder_model.onnx");
    let dec = dir.join("decoder_model.onnx");
    if enc.exists() && dec.exists() {
        return Ok((enc, dec));
    }
    Err(format!("ONNX model files not found in {}", dir.display()))
}

fn build_session(
    env: &Environment,
    path: &Path,
    try_dml: bool,
) -> Result<(Session, ExecutionBackend), String> {
    if try_dml {
        if let Ok(builder) = Session::builder(env) {
            if let Ok(builder) = builder.with_optimization_level(GraphOptimizationLevel::Level3) {
                if let Ok(mut builder) =
                    builder.with_execution_providers([DirectML::default().build()])
                {
                    if let Ok(session) = builder.commit_from_file(path) {
                        return Ok((session, ExecutionBackend::DirectMl));
                    }
                }
            }
        }
    }

    let session = Session::builder(env)
        .map_err(|e| format!("ORT session builder error: {e}"))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| format!("ORT optimization error: {e}"))?
        .with_execution_providers([CPU::default().build()])
        .map_err(|e| format!("ORT CPU provider error: {e}"))?
        .commit_from_file(path)
        .map_err(|e| format!("Failed to load {}: {e}", path.display()))?;

    Ok((session, ExecutionBackend::Cpu))
}

struct MarianSession {
    lang: TargetLang,
    backend: ExecutionBackend,
    encoder: Session,
    decoder: Session,
    tokenizer: SentencePieceTokenizer,
    dec_input_ids_name: String,
    dec_enc_hidden_name: String,
    dec_enc_mask_name: String,
}

impl MarianSession {
    fn load(env: &Environment, lang: TargetLang, dir: &Path) -> Result<Self, String> {
        let (enc_path, dec_path) = resolve_onnx_pair(dir)?;
        let tokenizer = SentencePieceTokenizer::from_model_dir(dir)?;
        let (encoder, enc_backend) = build_session(env, &enc_path, true)?;
        let (decoder, dec_backend) =
            build_session(env, &dec_path, enc_backend == ExecutionBackend::DirectMl)?;

        let backend = if enc_backend == ExecutionBackend::DirectMl
            && dec_backend == ExecutionBackend::DirectMl
        {
            ExecutionBackend::DirectMl
        } else {
            ExecutionBackend::Cpu
        };

        let find_input = |session: &Session, needles: &[&str], fallback: &str| -> String {
            for input in session.inputs() {
                let name = input.name();
                if needles.iter().any(|n| name.contains(n)) {
                    return name.to_string();
                }
            }
            fallback.to_string()
        };

        let dec_input_ids_name = find_input(&decoder, &["input_ids"], "input_ids");
        let dec_enc_hidden_name = find_input(
            &decoder,
            &["encoder_hidden_states", "encoder_outputs"],
            "encoder_hidden_states",
        );
        let dec_enc_mask_name = find_input(
            &decoder,
            &["encoder_attention_mask", "attention_mask"],
            "encoder_attention_mask",
        );

        Ok(Self {
            lang,
            backend,
            encoder,
            decoder,
            tokenizer,
            dec_input_ids_name,
            dec_enc_hidden_name,
            dec_enc_mask_name,
        })
    }

    fn translate_multiline(&mut self, text: &str) -> Result<String, String> {
        let mut out_lines = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                out_lines.push(String::new());
            } else {
                out_lines.push(self.translate_line(trimmed)?);
            }
        }
        Ok(out_lines.join("\n"))
    }

    fn translate_line(&mut self, line: &str) -> Result<String, String> {
        let mut token_ids = self.tokenizer.encode(line);
        if token_ids.is_empty() {
            return Ok(String::new());
        }
        if token_ids.len() > MAX_SOURCE_TOKENS {
            token_ids.truncate(MAX_SOURCE_TOKENS);
        }
        token_ids.push(self.tokenizer.eos_token_id);

        let src_len = token_ids.len();
        let attention_mask = vec![1i64; src_len];

        let input_tensor = Tensor::from_array(([1usize, src_len], token_ids))
            .map_err(|e| format!("Encoder input tensor error: {e}"))?;
        let mask_tensor = Tensor::from_array(([1usize, src_len], attention_mask.clone()))
            .map_err(|e| format!("Encoder mask tensor error: {e}"))?;

        let (hidden_shape, hidden_data): (Vec<usize>, Vec<f32>) = {
            let outputs = self
                .encoder
                .run(ort::inputs![
                    "input_ids" => input_tensor,
                    "attention_mask" => mask_tensor,
                ])
                .map_err(|e| format!("Encoder inference error: {e}"))?;

            let out_val = outputs
                .get("last_hidden_state")
                .or_else(|| outputs.get("encoder_hidden_states"))
                .or_else(|| (outputs.len() > 0).then(|| &outputs[0]))
                .ok_or_else(|| "Encoder produced no outputs".to_string())?;

            let (shape, slice) = out_val
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("Encoder output extract error: {e}"))?;
            (shape.iter().map(|&d| d as usize).collect(), slice.to_vec())
        };

        if hidden_shape.len() < 3 {
            return Err(format!("Unexpected encoder hidden shape: {hidden_shape:?}"));
        }

        let max_steps = (src_len * 3 + 32).min(MAX_DECODE_TOKENS);
        let mut output_tokens: Vec<i64> = Vec::with_capacity(max_steps + 1);
        output_tokens.push(self.tokenizer.pad_token_id);

        let mut last_token = -1i64;
        let mut repeat_run = 0usize;

        for _ in 0..max_steps {
            let dec_len = output_tokens.len();
            let dec_ids_tensor =
                Tensor::from_array(([1usize, dec_len], output_tokens.clone()))
                    .map_err(|e| format!("Decoder input_ids tensor error: {e}"))?;
            let enc_hidden_tensor =
                Tensor::from_array((hidden_shape.clone(), hidden_data.clone()))
                    .map_err(|e| format!("Decoder hidden tensor error: {e}"))?;
            let enc_mask_tensor =
                Tensor::from_array(([1usize, hidden_shape[1]], attention_mask.clone()))
                    .map_err(|e| format!("Decoder mask tensor error: {e}"))?;

            let next_token = {
                let inputs = vec![
                    (
                        self.dec_input_ids_name.as_str(),
                        dec_ids_tensor.into_dyn(),
                    ),
                    (
                        self.dec_enc_hidden_name.as_str(),
                        enc_hidden_tensor.into_dyn(),
                    ),
                    (
                        self.dec_enc_mask_name.as_str(),
                        enc_mask_tensor.into_dyn(),
                    ),
                ];
                let outputs = self
                    .decoder
                    .run(inputs)
                    .map_err(|e| format!("Decoder inference error: {e}"))?;

                let logits_val = outputs
                    .get("logits")
                    .or_else(|| (outputs.len() > 0).then(|| &outputs[0]))
                    .ok_or_else(|| "Decoder produced no logits".to_string())?;

                let (shape, logits) = logits_val
                    .try_extract_tensor::<f32>()
                    .map_err(|e| format!("Decoder logits extract error: {e}"))?;

                let vocab_size = *shape.last().unwrap_or(&0) as usize;
                if vocab_size == 0 {
                    return Err("Decoder returned empty logits".to_string());
                }
                let offset = (dec_len - 1) * vocab_size;
                let last_step_logits = logits
                    .get(offset..offset + vocab_size)
                    .ok_or_else(|| "Decoder logits slice out of bounds".to_string())?;

                let mut best_id = 0usize;
                let mut best_val = f32::NEG_INFINITY;
                for (idx, &v) in last_step_logits.iter().enumerate() {
                    if v > best_val {
                        best_val = v;
                        best_id = idx;
                    }
                }
                best_id as i64
            };

            if next_token == self.tokenizer.eos_token_id {
                break;
            }
            if next_token == last_token {
                repeat_run += 1;
                if repeat_run >= 6 {
                    break;
                }
            } else {
                last_token = next_token;
                repeat_run = 1;
            }
            output_tokens.push(next_token);
        }

        Ok(self.tokenizer.decode(&output_tokens[1..]))
    }
}

/// Lazy-loading Offline MarianMT engine manager.
#[derive(Default)]
pub struct OfflineTranslator {
    env: Option<Environment>,
    loaded: Option<MarianSession>,
}

impl OfflineTranslator {
    pub fn backend_label(&self) -> &'static str {
        self.loaded
            .as_ref()
            .map(|s| s.backend.label())
            .unwrap_or("Offline")
    }

    pub fn translate(&mut self, text: &str, lang: TargetLang) -> Result<String, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(String::new());
        }

        let need_load = self.loaded.as_ref().map_or(true, |s| s.lang != lang);
        if need_load {
            let folder = model_folder_name(lang);
            let dir = find_model_dir(lang).ok_or_else(|| {
                format!(
                    "Offline model missing: models/{folder} (for {})",
                    lang.label()
                )
            })?;
            if self.env.is_none() {
                let env = ort::init()
                    .with_name("dyi-ocr")
                    .build()
                    .map_err(|e| format!("ORT init error: {e}"))?;
                self.env = Some(env);
            }
            let env = self.env.as_ref().unwrap();
            let session = MarianSession::load(env, lang, &dir)?;
            self.loaded = Some(session);
        }

        self.loaded
            .as_mut()
            .ok_or_else(|| "Offline model not loaded".to_string())?
            .translate_multiline(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "loads local opus-mt-en-vi ONNX model and runs real inference"]
    fn offline_marian_translates_en_to_vi() {
        let mut engine = OfflineTranslator::default();
        let t0 = std::time::Instant::now();
        let out = engine
            .translate("Open the door\nGood morning!", TargetLang::Vi)
            .expect("offline translation failed");
        let elapsed = t0.elapsed();
        println!("Backend: {} | Elapsed: {:?} | Out:\n{}", engine.backend_label(), elapsed, out);
        assert!(!out.trim().is_empty());
        assert_ne!(out.trim(), "Open the door\nGood morning!");
    }
}
