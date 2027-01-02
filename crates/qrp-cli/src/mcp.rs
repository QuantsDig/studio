//! `quantsdig mcp`: the MCP entrance (docs/spec/runtime.md §1). A JSON-RPC 2.0 server over stdio
//! (one JSON message per line) whose tools are the 7 operations (`crate::OPERATIONS`) and the
//! Strategy exploration tools (`crate::explore::TOOLS`, runtime.md §1.3). An operation's call
//! runs the operation the same way the CLI does and returns the CLI's output as text: stdout,
//! then on failure the `qrp: <error>` line the CLI writes to stderr, with `isError` for a
//! non-zero exit. An exploration tool returns compact JSON as text, once (no `structuredContent` beside it).
//! `quantsdig mcp --read-only` serves only the tools that do not change the installation, the
//! Service or the saved definitions (`readOnlyHint`); the others are neither listed nor run.

use std::io::{BufRead, Write};
use std::process::ExitCode;

use serde_json::{Value, json};

use crate::OPERATIONS;
use crate::explore;
use crate::mcp_skills;

/// The argument that makes `quantsdig` serve MCP on stdio. Not an operation.
pub const MCP_ARG: &str = "mcp";

/// The flag after [`MCP_ARG`] that serves only the read-only tools.
pub const READ_ONLY_ARG: &str = "--read-only";

/// The flag after [`MCP_ARG`] that also serves `install` and `update`. They copy the dist
/// directory they are given and run its binary, so a client is given them only when the user
/// asks: a model led by a text it read could otherwise point them at any directory.
pub const WITH_INSTALL_ARG: &str = "--with-install";

/// Protocol revisions this server speaks, newest first. An `initialize` asking for another
/// revision is answered with the newest.
const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Whether a tool removes or interrupts something: `update` and `rollback` remove an old
/// release and, like `stop`, make a running fetch task `FAILED` (`INTERRUPTED`).
fn destructive(name: &str) -> bool {
    matches!(name, "update" | "rollback" | "stop")
}

/// Who is asking: a client that started `quantsdig mcp` on this machine (stdio), or one that reached
/// the remote entry over HTTP (remote.rs; `POST /mcp`) or, on this machine, the screen's own
/// port (`POST /mcp` there, api.rs; `Remote` too, with no other screen). Over
/// HTTP the Strategy
/// exploration tools only are served: the 7 operations replace the installation and stay on this machine.
/// Its tools ask the Service on `port` (the screen's own port of the process that answers),
/// and an entry that is `read_only` serves only the tools that change nothing.
#[derive(Clone, Copy)]
pub enum Profile<'a> {
    Stdio {
        read_only: bool,
        with_install: bool,
    },
    /// The remote entry: `screen` is the `host[:port]` of `public-origin`
    /// (`https://<screen>`), where a machine other than this one opens the screen; none
    /// without that file. The entry's own origin serves no page (remote.rs).
    Remote {
        read_only: bool,
        port: u16,
        screen: Option<&'a str>,
    },
}

/// The answer to one HTTP `POST /mcp` body (one JSON-RPC message, no batch), or `None` for a
/// notification (the caller answers 202).
pub fn handle_remote(
    body: &str,
    read_only: bool,
    port: u16,
    screen: Option<&str>,
) -> Option<Value> {
    handle(
        body,
        Profile::Remote {
            read_only,
            port,
            screen,
        },
    )
}

/// Whether an HTTP `POST /mcp` body calls a tool that computes (it then takes one of the
/// remote entry's places for computations, remote.rs).
pub fn remote_computes(body: &str) -> bool {
    serde_json::from_str::<Value>(body).is_ok_and(|message| {
        message["method"] == "tools/call"
            && matches!(
                message["params"]["name"].as_str(),
                Some("qql_run" | "qql_window" | "strategy_preview")
            )
    })
}

/// `qql_run`'s `evidence` (docs/spec/qql.md §5): only this server takes it, since it is the
/// process its caller started and writes where the caller says. The Service never sees it.
const EVIDENCE: &str = "evidence";

/// `schema` with `evidence` among `qql_run`'s properties.
fn with_evidence(tool: &str, mut schema: Value) -> Value {
    if tool == "qql_run" {
        schema["properties"][EVIDENCE] = json!({
            "type": "string",
            "description": "An existing directory of yours (absolute path). When given, the run's evidence is written there as one new JSON file: the query as run, its ids, the code and data view it ran over, the Settings, the result and its digest. QuantsDig keeps no copy of a result; without this nothing is written on your side. The answer's `evidence.file` is the file.",
        });
    }
    schema
}

/// Takes `evidence` out of `qql_run`'s arguments: the directory to write the run's evidence
/// to, checked before the run.
fn evidence_asked(
    tool: &str,
    arguments: &mut serde_json::Map<String, Value>,
) -> std::result::Result<Option<std::path::PathBuf>, String> {
    if tool != "qql_run" {
        return Ok(None);
    }
    match arguments.remove(EVIDENCE) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(dir)) => {
            let dir = std::path::PathBuf::from(dir);
            if dir.is_absolute() && dir.is_dir() {
                Ok(Some(dir))
            } else {
                Err("qql_run: `evidence` must be the absolute path of an existing directory".into())
            }
        }
        Some(_) => Err("qql_run: `evidence` must be a string".into()),
    }
}

/// Takes the canonical query out of a run's answer: the caller wrote the query, and its
/// canonical form is often the largest part of the answer. The evidence file (written before
/// this) keeps it, `qql_results` with the `run_id` gives it, and a plan (`explain`: no
/// `run_id`) keeps it, being what the plan is about.
fn without_query(tool: &str, answer: &mut Value) {
    if tool == "qql_run"
        && answer["run_id"].is_string()
        && let Value::Object(fields) = answer
    {
        fields.remove("query");
    }
}

/// Writes a run's answer (without its series) as a new file in `dir` and says in the answer
/// where, or why it could not: a run that was refused, or only explained, leaves none.
fn keep_evidence(dir: &std::path::Path, answer: &mut Value) {
    let (Some(query), Some(run)) = (answer["query_id"].as_str(), answer["run_id"].as_str()) else {
        answer[EVIDENCE] =
            json!({"file": null, "why": "no run to keep (refused, or explained only)"});
        return;
    };
    let short = |id: &str| id.chars().take(16).collect::<String>();
    let file = dir.join(format!("qql-{}-{}.json", short(query), short(run)));
    let mut kept = answer.clone();
    if let Some(kept) = kept.as_object_mut() {
        kept.remove("series");
        kept.insert("evidence_format".into(), json!(1));
    }
    let written = serde_json::to_vec_pretty(&kept)
        .map_err(std::io::Error::other)
        .and_then(|bytes| {
            use std::io::Write as _;
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&file)?;
            out.write_all(&bytes)?;
            Ok(bytes.len())
        });
    answer[EVIDENCE] = match written {
        Ok(bytes) => json!({"file": file, "bytes": bytes}),
        Err(error) => json!({"file": null, "why": error.to_string()}),
    };
}

/// Serves requests from stdin until it closes; with `read_only`, only the read-only tools;
/// `install` and `update` only with `with_install`.
pub fn run(read_only: bool, with_install: bool) -> ExitCode {
    let stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lines() {
        let Ok(line) = line else {
            return ExitCode::FAILURE;
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle(
            &line,
            Profile::Stdio {
                read_only,
                with_install,
            },
        ) && writeln!(stdout, "{response}")
            .and_then(|()| stdout.flush())
            .is_err()
        {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// The response to one message, or `None` for a notification.
fn handle(line: &str, profile: Profile<'_>) -> Option<Value> {
    let message: Value = match serde_json::from_str(line) {
        Ok(message) => message,
        Err(_) => return Some(error(Value::Null, PARSE_ERROR, "parse error")),
    };
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str);
    let (Some(id), Some(method)) = (id, method) else {
        return match message.get("method") {
            // A notification (`notifications/initialized`, `notifications/cancelled`) needs no
            // answer, and every request this server handles finishes before the next is read.
            Some(_) if message.get("id").is_none() => None,
            _ => Some(error(
                message.get("id").cloned().unwrap_or(Value::Null),
                INVALID_REQUEST,
                "invalid request",
            )),
        };
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => initialize(&params),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tools_list(profile)),
        // The skills are texts kept in the binary, the same for every profile: reading one
        // touches neither the data nor the Service.
        "resources/list" => Ok(mcp_skills::resources()),
        "resources/read" => mcp_skills::read(&params).map_err(|m| (INVALID_PARAMS, m)),
        "skills/list" => Ok(mcp_skills::list()),
        "skills/get" => mcp_skills::get(&params).map_err(|m| (INVALID_PARAMS, m)),
        "tools/call" => match profile {
            Profile::Stdio {
                read_only,
                with_install,
            } => tools_call(&params, read_only, with_install),
            Profile::Remote {
                read_only,
                port,
                screen,
            } => remote_call(&params, read_only, port, screen),
        },
        _ => Err((METHOD_NOT_FOUND, format!("method not found: {method}"))),
    };
    Some(match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => error(id, code, &message),
    })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// The number of the shape of the tools' answers (`serverInfo.answerFormat`). Raised when
/// an answer loses a field, a field is renamed or its type changes; not when a field is
/// added. A client that keeps what it learned of the answers can compare it with this
/// number. The history and the rule are in runtime.md (§1.3, 答えの形の版); the test
/// `the_answers_of_the_tools_keep_their_shape` (tests/mcp_strategy.rs) fails when an answer
/// of the recorded calls loses a field or changes a type, and says what to change.
pub(crate) const ANSWER_FORMAT: u32 = 2;

fn initialize(params: &Value) -> Result<Value, (i64, String)> {
    let requested = params["protocolVersion"].as_str();
    let version = PROTOCOL_VERSIONS
        .into_iter()
        .find(|v| Some(*v) == requested)
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    Ok(json!({
        "protocolVersion": version,
        // The skills are resources (`skill://<name>/SKILL.md`); the extension's empty object
        // says `skills/list` and `skills/get` are served and a directory read is not.
        "capabilities": {
            "tools": {},
            "resources": {},
            "extensions": {mcp_skills::EXTENSION: {}},
        },
        "serverInfo": {
            "name": "quantsdig",
            "version": env!("CARGO_PKG_VERSION"),
            "answerFormat": ANSWER_FORMAT,
        },
        "instructions": INSTRUCTIONS,
    }))
}

/// What a client should know before its first call (`initialize`'s `instructions`): the
/// order of the first checks, the smallest starts and the fields easily confused
/// (runtime.md §1.3). Kept short: the tools' descriptions say the rest.
pub(crate) const INSTRUCTIONS: &str = "Quants Dig Studio (QuantsDig for short; never \"Quants Studio\") researches Japanese equities on the user's own data. Free searches of the data go through qql_run (never read the files yourself); the Strategy tools read their own previews.
First, strategy_list: the data range (data.first, data.last, data.buyable_from), the saved Strategies with their versions (ids, names, descriptions; a script comes with `strategy_id`), and the Settings. Then choose from / to inside that range and a listed version.
feature_list shows the user's saved 分析指標 (formulas with names): call one by name inside a Strategy or QQL expression (`rsi(s, Period=14)`) instead of pasting its formula. feature_save and part_save keep a 分析指標 or a 部品 the user approves (the compile check runs first; nothing is saved when it fails).
The three smallest starts are in qql_examples: kind feature (examine an indicator: IC and quintiles), condition (compare a condition with same-day random instruments) and portfolio (try the whole trading over windows). With `kind`, qql_examples also returns `reference`, the whole grammar of that kind of query: read it before writing the kind for the first time. Where the texts differ, the grammar's authority is that `reference` for QQL and strategy_check's `definition` schema (with help: true, its reference) for DigScript; the tools' descriptions are the short core, the skills are procedures, and the handbook (handbook_read) is the explanation for people. Copy one, change it, and hand the user the result's page_url.
DigScript is the name of the language of the Strategy scripts and of the expressions in QQL and 分析指標 (it was called the DSL before; the diagnostics' codes still begin with DSL_). strategy_check with help: true returns its reference.
Easily confused:
- initial_cash is the test account's cash. In a qql portfolio and strategy_preview, settings (target_gross_budget_jpy, minimum_purchasable_lots) only decide which instruments may be bought (a minimum lot within the budget); they are not the cash. Both name them in the call (strategy_preview's minimum_purchasable_lots, a qql portfolio's settings with the budget too) and nothing is read from the Service's data settings, which only show what the screen offers as the first value of its fields; leaving them out is refused. The minimum lots are the run's, not the Strategy's.
- sessions count trading sessions, not calendar days: 245 is about one year. Without step_sessions a window starts on each month's first session; with it, every step_sessions sessions. Windows longer than their spacing overlap, so overlapping windows are not independent tests: only about period ÷ sessions of them are.
- Compare variants in one qql portfolio with vary (conditions, parameters, seeds; average, baseline, by), not with a call per variant: it costs far less and the plan is QuantsDig's. explain: true shows the plan without running. After picking the best of many vary runs, add deflate: true and select deflated: it gives the Deflated Sharpe Ratio, the chance that the best run is better than luck given how many were tried (this query's runs and the different runs of the same saved Strategy in the history; the count and its basis are in the result).
- A refusal's message says what to change; an unknown Strategy or version lists the saved ones.
A client that loads skills finds the same and more as skills of this server (skills/list): skill://qql-start/SKILL.md first, then the one for the kind of query. A client that does not load skills reads the same texts with qql_examples and `skill` (qql-start, qql-search, qql-strategy-testing, qql-fx, strategy-edit, pine-port).
When the user asks to change, tune or fix a Strategy, follow skill://strategy-edit/SKILL.md: read, change, check, test, vary, show, and save only once they approve.
When the user pastes TradingView Pine Script or asks to port it, follow skill://pine-port/SKILL.md: sort what moves, what moves with a different value and what does not, tell them, then write, check and try the script.
When the user asks how something works, where it is on the screen, what a word means or why something failed, look it up with handbook_search and handbook_read (the handbook of this version) before answering, and hand them the section's `page`.
To connect a broker or a data source QuantsDig does not ship, the person writes a provider of their own: read skill://provider-build/SKILL.md (or qql_examples with `skill` provider-build).";

/// The names of every tool a stdio client can be given, for the check that a skill names
/// only tools of this server.
#[cfg(test)]
pub fn tool_names() -> Vec<String> {
    let profile = Profile::Stdio {
        read_only: false,
        with_install: true,
    };
    tools_list(profile)["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect()
}

fn tools_list(profile: Profile<'_>) -> Value {
    let (read_only, operations, with_install) = match profile {
        Profile::Stdio {
            read_only,
            with_install,
        } => (read_only, true, with_install),
        Profile::Remote { read_only, .. } => (read_only, false, false),
    };
    let tools: Vec<Value> = OPERATIONS
        .iter()
        .filter(|_| operations)
        .filter(|tool| tool.read_only || !read_only)
        .filter(|tool| with_install || !tool.takes_dist)
        .map(|tool| {
            let schema = if tool.takes_dist {
                json!({
                    "type": "object",
                    "properties": {"dist_dir": {
                        "type": "string",
                        "description": "The dist directory (the quantsdig binary and BUILD_ID).",
                    }},
                    "required": ["dist_dir"],
                    "additionalProperties": false,
                })
            } else {
                json!({"type": "object", "properties": {}, "additionalProperties": false})
            };
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": schema,
                "annotations": {
                    "readOnlyHint": tool.read_only,
                    "destructiveHint": destructive(tool.name),
                    "idempotentHint": tool.read_only || tool.name == "stop",
                    "openWorldHint": false,
                },
            })
        })
        .chain(
            explore::TOOLS
                .iter()
                .filter(|tool| tool.read_only || !read_only)
                .filter(|tool| operations || tool.remote)
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        // `evidence` writes where the caller says on this machine: only the
                        // server the caller started takes it.
                        "inputSchema": if operations {
                            with_evidence(tool.name, tool.input_schema())
                        } else {
                            tool.input_schema()
                        },
                        // A Preview writes only the Service's temporary area, never the user's data;
                        // a save only adds a version (append-only), so it is not destructive.
                        "annotations": {
                            "readOnlyHint": tool.read_only,
                            "destructiveHint": tool.name == "strategy_delete",
                            "idempotentHint": tool.idempotent,
                            "openWorldHint": false,
                        },
                    })
                }),
        )
        .collect();
    json!({ "tools": tools })
}

/// A result's `page_url` as a machine other than this one opens it: the tools write the
/// address of this machine's own screen (`http://127.0.0.1:<port>/…`); the same page is at
/// `public-origin` (`screen`). The remote entry's own origin serves the API it lists and no
/// page (a page there is 404), so it is not the address. Without `public-origin` no other
/// machine opens the screen, and the address stays this machine's own.
fn reached_at(value: &mut Value, port: u16, screen: Option<&str>) {
    let Some(screen) = screen else {
        return;
    };
    let local = format!("http://127.0.0.1:{port}/");
    if let Some(path) = value["page_url"]
        .as_str()
        .and_then(|url| url.strip_prefix(&local))
    {
        value["page_url"] = json!(format!("https://{screen}/{path}"));
    }
}

/// The result of an exploration tool's call as MCP content: the value as text, once. No
/// `structuredContent` beside it on any entry: a client that hands both to its model reads
/// every result twice (no tool has an `outputSchema`, which is what would need it).
fn explored(result: Result<explore::Answer, explore::Refusal>) -> Value {
    match result {
        Ok(answer) => {
            let mut content = vec![json!({"type": "text", "text": answer.value.to_string()})];
            if let Some(png) = &answer.image {
                content
                    .push(json!({"type": "image", "data": base64(png), "mimeType": "image/png"}));
            }
            json!({"content": content, "isError": answer.is_error})
        }
        Err(refusal) => json!({
            "content": [{"type": "text", "text": refusal.text()}],
            "isError": true,
        }),
    }
}

/// `tools/call` over HTTP: the Strategy exploration tools, asked of the Service on `port` as
/// the tools of stdio ask it. The operations are not served, `evidence` is not taken (it is
/// not among the arguments), and a `read_only` entry serves only the tools that change nothing.
fn remote_call(
    params: &Value,
    read_only: bool,
    port: u16,
    screen: Option<&str>,
) -> Result<Value, (i64, String)> {
    let name = params["name"].as_str().unwrap_or_default();
    let Some(tool) = explore::TOOLS
        .iter()
        .find(|tool| tool.name == name && tool.remote)
    else {
        let served: Vec<&str> = explore::TOOLS
            .iter()
            .filter(|tool| tool.remote)
            .map(|tool| tool.name)
            .collect();
        return Err((
            INVALID_PARAMS,
            format!(
                "{name} is not served over HTTP (the Strategy tools are: {}; installing, starting and stopping stay on the machine itself)",
                served.join(", ")
            ),
        ));
    };
    if read_only && !tool.read_only {
        return Err((
            INVALID_PARAMS,
            format!("{name} is not served: this entry is read-only (`read-only` in remote-entry)"),
        ));
    }
    let arguments = match &params["arguments"] {
        Value::Null => serde_json::Map::new(),
        Value::Object(arguments) => arguments.clone(),
        _ => {
            return Ok(json!({
                "content": [{"type": "text", "text": "quantsdig: arguments must be an object\n"}],
                "isError": true,
            }));
        }
    };
    let mut answer = explore::call_at(port, name, &arguments);
    if let Ok(answer) = &mut answer {
        reached_at(&mut answer.value, port, screen);
        without_query(name, &mut answer.value);
    }
    Ok(explored(answer))
}

fn tools_call(params: &Value, read_only: bool, with_install: bool) -> Result<Value, (i64, String)> {
    let name = params["name"].as_str().unwrap_or_default();
    let explorer = explore::TOOLS.iter().find(|tool| tool.name == name);
    let operation = OPERATIONS.iter().find(|tool| tool.name == name);
    let reads = operation
        .map(|tool| tool.read_only)
        .or(explorer.map(|tool| tool.read_only));
    if read_only && reads == Some(false) {
        return Err((
            INVALID_PARAMS,
            format!(
                "{name} is not served: `quantsdig mcp {READ_ONLY_ARG}` serves only the read-only tools"
            ),
        ));
    }
    if !with_install && operation.is_some_and(|tool| tool.takes_dist) {
        return Err((
            INVALID_PARAMS,
            format!(
                "{name} is not served: it runs the binary of the directory it is given, so it is served only by `quantsdig mcp {WITH_INSTALL_ARG}` (or run `quantsdig {name} <dist>` in a terminal)"
            ),
        ));
    }
    if operation.is_none() && explorer.is_none() {
        let names: Vec<&str> = OPERATIONS.iter().map(|tool| tool.name).collect();
        let explorers: Vec<&str> = explore::TOOLS.iter().map(|tool| tool.name).collect();
        return Err((
            INVALID_PARAMS,
            format!(
                "unknown tool: {name} (the tools are the 7 operations: {}; and the Strategy tools: {})",
                names.join(", "),
                explorers.join(", ")
            ),
        ));
    }
    // Wrong arguments are a tool error the caller can read and correct, not a protocol error.
    let refuse = |reason: String| {
        Ok(json!({
            "content": [{"type": "text", "text": format!("quantsdig: {reason}\n")}],
            "isError": true,
        }))
    };
    let arguments = match &params["arguments"] {
        Value::Null => serde_json::Map::new(),
        Value::Object(arguments) => arguments.clone(),
        _ => return refuse("arguments must be an object".into()),
    };
    let Some(tool) = operation else {
        let mut arguments = arguments;
        let evidence = match evidence_asked(name, &mut arguments) {
            Ok(evidence) => evidence,
            Err(reason) => return refuse(reason),
        };
        let mut result = explore::call(name, &arguments);
        if let (Some(dir), Ok(answer)) = (&evidence, &mut result) {
            keep_evidence(dir, &mut answer.value);
        }
        if let Ok(answer) = &mut result {
            without_query(name, &mut answer.value);
        }
        return Ok(explored(result));
    };
    let unexpected: Vec<&str> = arguments
        .keys()
        .map(String::as_str)
        .filter(|key| !(tool.takes_dist && *key == "dist_dir"))
        .collect();
    if !unexpected.is_empty() {
        let takes = if tool.takes_dist {
            "takes only `dist_dir` (the dist directory)"
        } else {
            "takes no arguments"
        };
        return refuse(format!(
            "{name} {takes}; unexpected: {}",
            unexpected.join(", ")
        ));
    }
    let mut args = vec![tool.name];
    if tool.takes_dist {
        match arguments.get("dist_dir") {
            Some(Value::String(dist)) => args.push(dist),
            Some(_) => return refuse(format!("{name}: `dist_dir` must be a string")),
            None => {
                return refuse(format!(
                    "{name} needs `dist_dir`: the dist directory (the quantsdig binary, BUILD_ID and web/)"
                ));
            }
        }
    }
    let mut out = Vec::new();
    let result = crate::operate(&args, &mut out);
    let mut text = String::from_utf8_lossy(&out).into_owned();
    if let Err(error) = &result {
        text.push_str(&format!("quantsdig: {error}\n"));
    }
    Ok(json!({
        "content": [{"type": "text", "text": text}],
        "isError": result.is_err(),
    }))
}

/// Standard base64 with padding (an image content's `data`).
pub(crate) fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (k, b)| n | u32::from(*b) << (16 - 8 * k));
        for k in 0..4 {
            out.push(if k <= chunk.len() {
                DIGITS[(n >> (18 - 6 * k) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{explore, explored, reached_at};
    use serde_json::json;

    #[test]
    fn base64_pads_the_last_group() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foo"), "Zm9v");
        assert_eq!(super::base64(&[0xfb, 0xff, 0xbf]), "+/+/");
    }

    #[test]
    fn a_page_url_of_the_remote_entry_is_at_the_screens_public_origin() {
        let screen = Some("mac.tail1234.ts.net");
        let mut value = json!({"page_url": "http://127.0.0.1:8000/qql/run/r1", "rows": 1});
        reached_at(&mut value, 8000, screen);
        assert_eq!(value["page_url"], "https://mac.tail1234.ts.net/qql/run/r1");
        assert_eq!(value["rows"], 1);
        // No public-origin: no other machine opens the screen, the address stays as it is.
        let mut local = json!({"page_url": "http://127.0.0.1:8000/qql/run/r1"});
        reached_at(&mut local, 8000, None);
        assert_eq!(local["page_url"], "http://127.0.0.1:8000/qql/run/r1");
        // Not this Service's own address, or no page at all: left as it is.
        let mut other = json!({"page_url": "http://127.0.0.1:9000/qql/run/r1"});
        reached_at(&mut other, 8000, screen);
        assert_eq!(other["page_url"], "http://127.0.0.1:9000/qql/run/r1");
        let mut none = json!({"rows": 1});
        reached_at(&mut none, 8000, screen);
        assert_eq!(none, json!({"rows": 1}));
    }

    /// `qql_sweep` asks routes the remote door's list (`remote::allows`) does not name, so the
    /// remote entry's `POST /mcp` neither lists nor serves it (the same door answers 403 to
    /// the HTTP routes); the tools run by `quantsdig mcp` on this machine still have it.
    #[test]
    fn qql_sweep_stays_on_this_machine_as_the_remote_door_refuses_its_routes() {
        for (method, segments) in [
            ("POST", vec!["qql", "sweeps"]),
            ("GET", vec!["qql", "sweeps"]),
            ("GET", vec!["qql", "sweeps", "0a1b2c3d-1"]),
            ("GET", vec!["qql", "sweeps", "0a1b2c3d-1", "rows"]),
            ("POST", vec!["qql", "sweeps", "0a1b2c3d-1", "cancel"]),
            ("POST", vec!["qql", "sweeps", "0a1b2c3d-1", "resume"]),
            ("POST", vec!["qql", "sweeps", "0a1b2c3d-1", "delete"]),
        ] {
            assert!(
                !crate::remote::allows(method, &segments),
                "{method} {segments:?}"
            );
        }
        let names = |value: &serde_json::Value| -> Vec<String> {
            value["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool["name"].as_str().unwrap().to_owned())
                .collect()
        };
        let list = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        for read_only in [false, true] {
            let remote = super::handle_remote(list, read_only, 8000, None).unwrap();
            assert!(!names(&remote).iter().any(|name| name == "qql_sweep"));
        }
        let remote = super::handle_remote(list, false, 8000, None).unwrap();
        assert!(names(&remote).iter().any(|name| name == "qql_run"));
        let call = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"qql_sweep","arguments":{"action":"status"}}}"#;
        let refused = super::handle_remote(call, false, 8000, None).unwrap();
        assert_eq!(refused["error"]["code"], super::INVALID_PARAMS);
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("qql_sweep is not served over HTTP")
        );
        let local = super::handle(
            list,
            super::Profile::Stdio {
                read_only: false,
                with_install: false,
            },
        )
        .unwrap();
        assert!(names(&local).iter().any(|name| name == "qql_sweep"));
    }

    /// The doors an AI has to the Service are two: a tool of the screen (`by: webmcp:<name>` at `POST /api/fx/orders`, held back
    /// by the guard of fx_orders_held.rs while a plan of the pair stopped unlooked at) and this server's tools. This server has no
    /// tool for a currency order, and its remote entry takes no call of `fx/` at all: an AI that reaches the Service by it sends no order.
    #[test]
    fn no_tool_of_this_server_and_no_call_of_its_remote_entry_places_a_currency_order() {
        let list = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        for read_only in [false, true] {
            for with_install in [false, true] {
                let local = super::handle(
                    list,
                    super::Profile::Stdio {
                        read_only,
                        with_install,
                    },
                )
                .unwrap();
                let remote = super::handle_remote(list, read_only, 8000, None).unwrap();
                for listed in [local, remote] {
                    for tool in listed["result"]["tools"].as_array().unwrap() {
                        let name = tool["name"].as_str().unwrap();
                        assert!(!name.contains("order") && !name.contains("fx_"), "{name}");
                    }
                }
            }
        }
        for segments in [
            vec!["fx", "orders"],
            vec!["fx", "orders", "checked"],
            vec!["fx", "ledger", "checked"],
        ] {
            assert!(!crate::remote::allows("POST", &segments), "{segments:?}");
        }
    }

    #[test]
    fn every_entry_sends_a_result_once() {
        let answer = || {
            Ok(explore::Answer {
                value: json!({"rows": 1}),
                is_error: false,
                image: None,
            })
        };
        let sent = explored(answer());
        assert!(sent.get("structuredContent").is_none());
        assert_eq!(sent["content"][0]["text"], r#"{"rows":1}"#);
        assert_eq!(sent["isError"], false);
    }
}
