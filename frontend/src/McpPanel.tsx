import { PRODUCT_NAME } from "./brand";
import { useEffect, useState } from "react";
import { mcpApi, type McpConfig } from "./api";
import { useT } from "./i18n";
import { tn } from "./i18n/nodes";

const q = (text: string) => JSON.stringify(text);

/** The registration as Claude Desktop's `claude_desktop_config.json` (and clients that read the same shape). */
export function jsonConfig(c: McpConfig): string {
  return JSON.stringify({ mcpServers: { quantsdig: { command: c.command, args: c.args, env: c.env } } }, null, 2);
}

/** The registration as `~/.codex/config.toml` (Codex and the ChatGPT desktop app's STDIO entry). */
export function tomlConfig(c: McpConfig): string {
  const env = Object.entries(c.env).map(([k, v]) => `${k} = ${q(v)}`).join(", ");
  return `[mcp_servers.quantsdig]\ncommand = ${q(c.command)}\nargs = [${c.args.map(q).join(", ")}]\nenv = { ${env} }\n`;
}

function Block({ title, text }: { title: string; text: string }) {
  const t = useT();
  const [copied, setCopied] = useState("");
  return <div>
    <h3>{title}</h3>
    <pre className="mcp-config" tabIndex={0}>{text}</pre>
    <button type="button" className="secondary" onClick={() => {
      navigator.clipboard.writeText(text).then(() => setCopied(t("mcp.copied")), () => setCopied(t("mcp.copyFail")));
    }}>{t("mcp.copy", { title })}</button>
    {copied && <span role="status"> {copied}</span>}
  </div>;
}

/** What to paste into an AI client to let it use Quants Dig Studio through MCP (runtime.md §1.3). */
export default function McpPanel() {
  const t = useT();
  const [config, setConfig] = useState<McpConfig>();
  const [error, setError] = useState("");
  useEffect(() => { mcpApi.config().then(setConfig, e => setError(e instanceof Error ? e.message : String(e))); }, []);
  if (error) return <p role="alert">{error}</p>;
  if (!config) return <p role="status">{t("setup.loading")}</p>;
  return <div className="mcp-panel">
    <p className="muted">{tn("mcp.body", { name: PRODUCT_NAME, home: <code>{config.env.QUANTSDIG_HOME}</code>, start: <code>quantsdig start</code> })}</p>
    <Block title={t("mcp.json")} text={jsonConfig(config)} />
    <Block title={t("mcp.toml")} text={tomlConfig(config)} />
    {!config.stable && <p className="muted">{tn("mcp.unstable", { command: <code>quantsdig</code> })}</p>}
  </div>;
}
