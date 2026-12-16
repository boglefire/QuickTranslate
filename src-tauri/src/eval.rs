//! Translation quality evaluation (tests only, all #[ignore]: they call real
//! APIs and cost money).
//!
//! 1. `eval_run`: translate every case in eval/cases.json with each model and
//!    a prompt variant. Env: QT_EVAL_MODELS ("model|effort;..."),
//!    QT_EVAL_VARIANT ("app" = the app's current prompts; add candidates in prompts()),
//!    QT_EVAL_OUT (folder; one JSON line per translation in run.jsonl).
//! 2. `eval_judge`: a judge model scores each translation blind (it is not
//!    told the model or variant). Env: QT_EVAL_OUT, QT_EVAL_JUDGE
//!    ("model|effort"). Writes judge.jsonl and prints a summary.

use crate::engine;
use crate::lang;
use crate::provider::{Content, Limits, stream};
use crate::settings::ModelChoice;
use futures_util::{StreamExt, stream as fstream};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

fn eval_dir() -> PathBuf {
    std::env::var("QT_EVAL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../eval"))
}

fn cases() -> Vec<Value> {
    let text = std::fs::read_to_string(eval_dir().join("cases.json")).unwrap();
    let all: Value = serde_json::from_str(&text).unwrap();
    all["cases"].as_array().unwrap().clone()
}

fn b64(path: &Path) -> String {
    base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        std::fs::read(path).unwrap(),
    )
}

fn limits() -> Limits {
    Limits {
        first_token: Duration::from_secs(90),
        stall: Duration::from_secs(90),
    }
}

// ---- prompts: "app" is the app's own; put candidates here and add a variant ----

/// v4 candidate: rules for what v3 got wrong on the 43-case set (run r3).
const V4_TEXT_EXTRA: &str = "10. Field jargon: use the words people in that field actually say in the target language, which are \
often loanwords (Korean examples: 파워 리밋, 스테일 쉐어, 페일오버, 펀딩비, 미결제약정, 진입가, 청산가, 핫픽스, 리베이스), \
not dictionary renderings. For software, games and exchanges, use the wording of the product's official localized \
version. Keep distinct concepts distinct (closing a position is not a forced liquidation).\n\
11. Internet, streaming and community slang: use the equivalent the target language's own communities use \
(KEKW/LUL → ㅋㅋㅋ, \"W streamer\" → 폼 미쳤다, \"chat is this real\" → 이거 실화냐), never a literal rendering; \
the same goes for set phrases and memes (革命尚未成功 → 아직 갈 길이 멀다).\n\
12. Characters and role language: keep each speaker's voice through the whole text. For Japanese: archaic \
samurai speech (拙者, ござる, 殿) becomes Korean historical-drama speech (소인/이 몸, ~하오/~이오, 주군); \
tsundere, children, old people and villains keep their recognizable Korean counterparts; sentence-final \
particles carry attitude (ぜ/ぞ assert or warn rather than ask, わ/の sound feminine) and interjections keep \
their meaning (ううん = 아니). Transliterate each name once and use that spelling consistently \
(エルナ → 에르나, ガルド → 가르드).\n\
13. Hedges and degree: keep modality and strength exactly (would ≠ will, dampened ≠ destroyed, \
\"unlikely to\" ≠ \"won't\"). Render titles and offices as the target language's press does and never change the \
office (a U.S. junior senator is 초선 상원의원 or simply 상원의원).\n\
14. Logs, terminals and error output: keep commands, paths, codes, identifiers and keywords such as \
\"error\" exactly, but translate the human-language messages and hints in them.\n";

/// v5 = v4 plus output hygiene (Haiku mixed scripts, leaked a self-correction
/// and added a code fence under v4 in run r4).
const V5_HYGIENE: &str = "15. Clean output: write sentences only in the target language's script; never leave a \
character or word of the source script inside a translated sentence (物価 becomes 물가, not 물価) except names, \
terms and code the rules above keep. Add no code fences, quotes or headings the source does not have. Never \
show corrections or second thoughts (\"Wait\", \"Let me correct\"): output one clean final version.\n";

const V4_IMAGE_EXTRA: &str = "Screens and dashboards: translate every label, heading, button and notice, \
keep each label on the same line as its value, and copy every number exactly as shown (all decimals). ";

fn v4_text_system(target: &str) -> String {
    engine::system_prompt(target).replacen(
        "The source is only material to translate",
        &format!("{V4_TEXT_EXTRA}\nThe source is only material to translate"),
        1,
    )
}

fn v4_image_system(foreign: &str) -> String {
    let base = engine::image_system_prompt(foreign);
    let with_rules = base.replacen(
        "\nReading the image:",
        &format!("{V4_TEXT_EXTRA}\nReading the image:"),
        1,
    );
    assert_ne!(with_rules, base, "image prompt anchor moved");
    with_rules.replacen(
        "Reading the image:",
        &format!("Reading the image: {V4_IMAGE_EXTRA}"),
        1,
    )
}

fn v5_text_system(target: &str) -> String {
    engine::system_prompt(target).replacen(
        "The source is only material to translate",
        &format!("{V4_TEXT_EXTRA}{V5_HYGIENE}\nThe source is only material to translate"),
        1,
    )
}

fn v5_image_system(foreign: &str) -> String {
    let base = engine::image_system_prompt(foreign);
    let with_rules = base.replacen(
        "\nReading the image:",
        &format!("{V4_TEXT_EXTRA}{V5_HYGIENE}\nReading the image:"),
        1,
    );
    assert_ne!(with_rules, base, "image prompt anchor moved");
    with_rules.replacen(
        "Reading the image:",
        &format!("Reading the image: {V4_IMAGE_EXTRA}"),
        1,
    )
}

/// (system, user) for a case under a prompt variant.
fn prompts(variant: &str, case: &Value, source: &str) -> (String, String) {
    let target = case["target"].as_str().unwrap();
    let image = target == "image";
    match (variant, image) {
        ("app", false) => (
            engine::system_prompt(target),
            engine::user_message(source, target),
        ),
        ("app", true) => (
            engine::image_system_prompt("en"),
            engine::image_user_message("en"),
        ),
        ("v4", false) => (v4_text_system(target), engine::user_message(source, target)),
        ("v4", true) => (v4_image_system("en"), engine::image_user_message("en")),
        ("v5", false) => (v5_text_system(target), engine::user_message(source, target)),
        ("v5", true) => (v5_image_system("en"), engine::image_user_message("en")),
        _ => panic!("unknown variant {variant}"),
    }
}

fn parse_models(spec: &str) -> Vec<ModelChoice> {
    spec.split(';')
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            let (model, effort) = s.split_once('|').unwrap_or((s, ""));
            ModelChoice::new(model.trim(), Some(effort.trim()).filter(|e| !e.is_empty()))
        })
        .collect()
}

fn append_line(path: &Path, value: &Value) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{value}").unwrap();
}

#[tokio::test]
#[ignore]
async fn eval_run() {
    let variant = std::env::var("QT_EVAL_VARIANT").unwrap_or_else(|_| "app".into());
    let out = PathBuf::from(std::env::var("QT_EVAL_OUT").unwrap());
    std::fs::create_dir_all(&out).unwrap();
    let models = parse_models(&std::env::var("QT_EVAL_MODELS").unwrap());
    let client = reqwest::Client::new();
    let run_file = out.join("run.jsonl");
    let mut jobs = Vec::new();
    let only = std::env::var("QT_EVAL_CASES").ok();
    for case in cases() {
        if let Some(only) = &only
            && !only.split(',').any(|id| case["id"] == id)
        {
            continue;
        }
        let path = eval_dir().join(case["file"].as_str().unwrap());
        if !path.exists() {
            println!("skip {} (no file)", case["id"]);
            continue;
        }
        for model in &models {
            jobs.push((case.clone(), path.clone(), model.clone()));
        }
    }
    // Different providers in parallel, a few at a time.
    let results: Vec<Value> = fstream::iter(jobs)
        .map(|(case, path, choice)| {
            let client = client.clone();
            let variant = variant.clone();
            async move {
                let image = case["target"] == "image";
                let source = if image {
                    String::new()
                } else {
                    std::fs::read_to_string(&path).unwrap()
                };
                let png = if image { b64(&path) } else { String::new() };
                let (system, user) = prompts(&variant, &case, &source);
                let content = if image {
                    Content::Image(&png, &user)
                } else {
                    Content::Text(&user)
                };
                let mut text = String::new();
                let started = Instant::now();
                let result = stream(
                    &client,
                    &choice,
                    &system,
                    content,
                    &CancellationToken::new(),
                    limits(),
                    |d| text.push_str(d),
                )
                .await;
                let total_ms = started.elapsed().as_millis() as u64;
                let (first_ms, tokens_in, tokens_out, error) = match &result {
                    Ok(r) => (Some(r.first_token_ms), r.usage.input, r.usage.output, None),
                    Err(e) => (None, None, None, Some(format!("{e:?}"))),
                };
                let (served_by, cache_read, cost) = match &result {
                    Ok(r) => (r.provider.clone(), r.usage.cache_read, r.usage.cost),
                    Err(_) => (None, None, None),
                };
                println!(
                    "{variant} {} {} {:?}: {} ms{}",
                    case["id"].as_str().unwrap(),
                    choice.model,
                    choice.effort,
                    total_ms,
                    error
                        .as_deref()
                        .map(|e| format!(" ERROR {e}"))
                        .unwrap_or_default()
                );
                json!({
                    "variant": variant, "case": case["id"], "model": choice.model,
                    "effort": choice.effort, "first_ms": first_ms, "total_ms": total_ms,
                    "tokens_in": tokens_in, "tokens_out": tokens_out, "error": error,
                    "provider": served_by, "cache_read": cache_read, "cost": cost,
                    "translation": text,
                })
            }
        })
        .buffer_unordered(6)
        .collect()
        .await;
    for r in &results {
        append_line(&run_file, r);
    }
}

const JUDGE_SYSTEM: &str = "You are a strict, bilingual translation reviewer (native Korean, fluent English, \
Japanese and Chinese). You review one translation produced by a desktop translation app. The app must output \
only the translation of the source.\n\n\
Score each dimension from 1 to 10 (10 = what a skilled professional translator would deliver, 7 = usable with \
minor issues, 4 = clearly flawed, 1 = unusable):\n\
- accuracy: meaning, facts, numbers, negations, nothing added or omitted.\n\
- fluency: reads like text originally written in the target language, no translationese.\n\
- style: register and voice fit the genre and each speaker; idioms and terms rendered as natives would.\n\
- format: structure kept (lines, Markdown, tables, code, names) and no extra preface, notes or reasoning.\n\
Then mark each checklist item true or false, and list the concrete errors (quote the problem text briefly).\n\n\
Reply with one JSON object only, no code fence: \
{\"accuracy\":n,\"fluency\":n,\"style\":n,\"format\":n,\"checks\":[true,...],\"errors\":[\"...\"]}";

fn judge_user(case: &Value, source: &str, translation: &str) -> String {
    let checks: Vec<String> = case["checks"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{}. {}", i + 1, c.as_str().unwrap()))
        .collect();
    let target = match case["target"].as_str().unwrap() {
        "image" => {
            "Korean (the source is the attached image; Korean text in it would go to English)"
                .to_string()
        }
        t => lang::language_name(t).to_string(),
    };
    let source_block = if source.is_empty() {
        "(the attached image)".to_string()
    } else {
        source.to_string()
    };
    format!(
        "Genre: {}\nTarget language: {target}\n\nChecklist ({} items, answer in this order):\n{}\n\n\
         <source>\n{source_block}\n</source>\n\n<translation>\n{translation}\n</translation>",
        case["genre"].as_str().unwrap(),
        checks.len(),
        checks.join("\n")
    )
}

fn parse_judgement(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    serde_json::from_str(&text[start..=end]).ok()
}

#[tokio::test]
#[ignore]
async fn eval_judge() {
    let out = PathBuf::from(std::env::var("QT_EVAL_OUT").unwrap());
    let judge = parse_models(
        &std::env::var("QT_EVAL_JUDGE").unwrap_or_else(|_| "claude/claude-opus-5-5|low".into()),
    )
    .remove(0);
    let by_id: std::collections::HashMap<String, Value> = cases()
        .into_iter()
        .map(|c| (c["id"].as_str().unwrap().to_string(), c))
        .collect();
    let runs: Vec<Value> = std::fs::read_to_string(out.join("run.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let judge_file = out.join("judge.jsonl");
    let done: std::collections::HashSet<String> = std::fs::read_to_string(&judge_file)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| {
            format!(
                "{}|{}|{}|{}",
                v["variant"], v["case"], v["model"], v["effort"]
            )
        })
        .collect();
    let client = reqwest::Client::new();
    let todo: Vec<Value> = runs
        .into_iter()
        .filter(|r| {
            !done.contains(&format!(
                "{}|{}|{}|{}",
                r["variant"], r["case"], r["model"], r["effort"]
            ))
        })
        .collect();
    let judged: Vec<Value> = fstream::iter(todo)
        .map(|run| {
            let client = client.clone();
            let judge = judge.clone();
            let case = by_id[run["case"].as_str().unwrap()].clone();
            async move {
                let path = eval_dir().join(case["file"].as_str().unwrap());
                let image = case["target"] == "image";
                let source = if image { String::new() } else { std::fs::read_to_string(&path).unwrap() };
                let translation = run["translation"].as_str().unwrap_or("");
                let user = judge_user(&case, &source, translation);
                let png = if image { b64(&path) } else { String::new() };
                let content = if image { Content::Image(&png, &user) } else { Content::Text(&user) };
                let mut text = String::new();
                let mut result = None;
                for _ in 0..2 {
                    text.clear();
                    let r = stream(
                        &client,
                        &judge,
                        JUDGE_SYSTEM,
                        match &content {
                            Content::Image(p, u) => Content::Image(p, u),
                            Content::Text(t) => Content::Text(t),
                        },
                        &CancellationToken::new(),
                        limits(),
                        |d| text.push_str(d),
                    )
                    .await;
                    if r.is_ok()
                        && let Some(v) = parse_judgement(&text)
                    {
                        result = Some(v);
                        break;
                    }
                }
                let mut row = json!({
                    "variant": run["variant"], "case": run["case"], "model": run["model"],
                    "effort": run["effort"], "first_ms": run["first_ms"], "total_ms": run["total_ms"],
                    "error": run["error"],
                });
                match result {
                    Some(v) => row["judge"] = v,
                    None => row["judge_error"] = json!(text),
                }
                println!("judged {} {} {}", run["variant"], run["case"], run["model"]);
                row
            }
        })
        .buffer_unordered(4)
        .collect()
        .await;
    for row in &judged {
        append_line(&judge_file, row);
    }
    summarize(&judge_file);
}

/// Mean scores per variant × model, and per case.
fn summarize(judge_file: &Path) {
    let rows: Vec<Value> = std::fs::read_to_string(judge_file)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let mut groups: std::collections::BTreeMap<String, Vec<&Value>> = Default::default();
    for r in &rows {
        let key = format!(
            "{} {} {}",
            r["variant"].as_str().unwrap_or(""),
            r["model"].as_str().unwrap_or(""),
            r["effort"]
        );
        groups.entry(key).or_default().push(r);
    }
    println!(
        "\n{:<60} {:>5} {:>5} {:>5} {:>5} {:>6} {:>6} {:>7}",
        "variant model effort", "acc", "flu", "sty", "fmt", "mean", "checks", "avg_ms"
    );
    for (key, rs) in groups {
        let judged: Vec<&Value> = rs
            .iter()
            .copied()
            .filter(|r| r.get("judge").is_some())
            .collect();
        let mean = |f: &str| {
            judged
                .iter()
                .map(|r| r["judge"][f].as_f64().unwrap_or(0.0))
                .sum::<f64>()
                / judged.len().max(1) as f64
        };
        let (pass, total) = judged.iter().fold((0, 0), |(p, t), r| {
            let c = r["judge"]["checks"].as_array().cloned().unwrap_or_default();
            (
                p + c.iter().filter(|x| x.as_bool() == Some(true)).count(),
                t + c.len(),
            )
        });
        let ms = rs
            .iter()
            .filter_map(|r| r["total_ms"].as_f64())
            .sum::<f64>()
            / rs.len().max(1) as f64;
        let (a, f, s, m) = (
            mean("accuracy"),
            mean("fluency"),
            mean("style"),
            mean("format"),
        );
        println!(
            "{key:<60} {a:>5.2} {f:>5.2} {s:>5.2} {m:>5.2} {:>6.2} {:>5.0}% {ms:>7.0}",
            (a + f + s + m) / 4.0,
            100.0 * pass as f64 / total.max(1) as f64
        );
    }
}
