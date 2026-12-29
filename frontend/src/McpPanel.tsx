import { PRODUCT_NAME } from "./brand";
import { useEffect, useState } from "react";
import { mcpApi, type McpConfig } from "./api";

const q = (text: string) => JSON.stringify(text);

/** The registration as Claude Desktop's `claude_desktop_config.json` (and clients that read the same shape). */
export function jsonConfig(c: McpConfig): string {
  return JSON.stringify({ mcpServers: { qrp: { command: c.command, args: c.args, env: c.env } } }, null, 2);
}

/** The registration as `~/.codex/config.toml` (Codex and the ChatGPT desktop app's STDIO entry). */
export function tomlConfig(c: McpConfig): string {
  const env = Object.entries(c.env).map(([k, v]) => `${k} = ${q(v)}`).join(", ");
  return `[mcp_servers.qrp]\ncommand = ${q(c.command)}\nargs = [${c.args.map(q).join(", ")}]\nenv = { ${env} }\n`;
}

function Block({ title, text }: { title: string; text: string }) {
  const [copied, setCopied] = useState("");
  return <div>
    <h3>{title}</h3>
    <pre className="mcp-config" tabIndex={0}>{text}</pre>
    <button type="button" className="secondary" onClick={() => {
      navigator.clipboard.writeText(text).then(() => setCopied("コピーしました。"), () => setCopied("コピーできませんでした。上の文字を選んでコピーしてください。"));
    }}>コピー（{title}）</button>
    {copied && <span role="status"> {copied}</span>}
  </div>;
}

/** What to paste into an AI client to let it use QRP through MCP (runtime.md §1.3). */
export default function McpPanel() {
  const [config, setConfig] = useState<McpConfig>();
  const [error, setError] = useState("");
  useEffect(() => { mcpApi.config().then(setConfig, e => setError(e instanceof Error ? e.message : String(e))); }, []);
  if (error) return <p role="alert">{error}</p>;
  if (!config) return <p role="status">読込中…</p>;
  return <div className="mcp-panel">
    <p className="muted">AIのアプリに、次の設定をそのまま貼ると、AIが{PRODUCT_NAME}を読み取り専用で使えます（データを直接は読まず、検索はQQL、定義の確認と試算はStrategyのtoolを通ります）。この画面のデータの場所は <code>{config.env.QRP_HOME}</code> です。AIが使う検索と試算は動いているServiceに頼るので、アプリ（または <code>quantsdig start</code>）を起動しておきます。</p>
    <Block title="Claude Desktop など（JSON）" text={jsonConfig(config)} />
    <Block title="Codex・ChatGPTのデスクトップアプリ（TOML）" text={tomlConfig(config)} />
    {!config.stable && <p className="muted">この設定は今の版の <code>qrp</code> を直接指します。アプリを更新して版が替わったら、ここからコピーし直してください。</p>}
  </div>;
}
