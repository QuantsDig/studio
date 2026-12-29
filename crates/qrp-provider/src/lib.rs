//! Provider Spec 0.1 の QRP 側クライアント(docs/spec/provider.md)。
//!
//! 会社名では分岐しない。ここは「1行1JSON」を話す相手(子プロセスまたは常駐プロセス)との
//! 接続・握手・要求と応答の対応づけ・通知の欠け検出だけを持つ。状態機械と再接続は
//! 上位(Service の接続管理)が `Session` を作り直して行う。

pub mod data;
pub mod history;
pub mod manager;
pub mod manifest;
pub mod protocol;
pub mod session;
pub mod time;

pub use manager::{CheckReport, Config, Listener, Manager, State, Status};
pub use manifest::{Launch, Manifest, ManifestError};
pub use protocol::{Event, ProviderError, Range, Version};
pub use session::{CallError, OpenFailure, Options, Session, SessionError};
