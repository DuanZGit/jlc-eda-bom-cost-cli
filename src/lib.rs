//! jlc-bom-cost 库：解析 .eprj3 工程、查询立创价格、生成成本报告。

pub mod analyze;
pub mod csv;
pub mod eprj3;
pub mod jlc;
pub mod lcsc;
pub mod report;
pub mod szlcsc;

use std::sync::OnceLock;
use std::time::Duration;

/// 共享 HTTP agent（复用 TCP/TLS 连接，减少每次请求的握手开销）
pub fn agent() -> &'static ureq::Agent {
    static A: OnceLock<ureq::Agent> = OnceLock::new();
    A.get_or_init(|| ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build())
}

pub const UA: &str = "jlc-bom-cost/0.1 (+https://github.com/DuanZGit/jlc-eda-bom-cost-cli)";
