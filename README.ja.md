# architecture-analyzer-rs

Human と AI Developer のための Architecture as Code — Rust プロジェクト向け静的アーキテクチャ解析。

本プロジェクトは [mao2009/ArchitectureAnalyzer](https://github.com/mao2009/ArchitectureAnalyzer)
（C# / Roslyn 版）の Rust 移植である。バージョン管理された**アーキテクチャ契約**を Cargo
ワークスペースに強制する。どの crate・module が何に依存してよいか、どの API が禁止か、
`unsafe` をどう扱うか、どの層にも属さないコードをどう扱うかを宣言する。

- 契約を Single Source of Truth とする（`architecture.contract.json`、schema version 1）
- Stable Rust のみ。Linux / Windows / macOS 対応
- 決定論的で再現可能な診断（human-readable + JSON）
- Fail-closed:未知の設定・未知の schema version・解析不能コードを「正常」とはみなさない

## 状態（R1）

実装・テスト済み:契約の読み込みと検証、Cargo 依存グラフ解析
（normal / dev / build / rename / optional / target-specific）、`syn` ベースの module/`use` 解析
（inline・file module、`pub use`、alias、`crate::`/`self::`/`super::`、visibility）、禁止 API 検出、
未分類コードの扱い、外部 crate の allow/deny、`unsafe` ポリシー、未解決解析の追跡と strict
モード、CLI（`init` / `check` / `explain` / `graph`）、JSON Schema とモデルの整合性テスト、
本リポジトリ自身への適用（dogfooding）。

後続フェーズに延期:例外（justification 付き）の個別指定、循環検出、baseline ファイル、
SARIF 出力、コード生成、高度な意味解析（re-export 越しの名前解決、マクロ展開、`cfg` 分岐）。

解析の能力と限界は [docs/limitations.md](docs/limitations.md)、C# 版との対応は
[docs/rule-mapping.md](docs/rule-mapping.md) を参照。

## インストール

Rust 1.89 以上（stable）が必要。

```sh
cargo install --path crates/cargo-architecture
cargo architecture --help
```

## Quick start

```sh
cd examples/quickstart
cargo architecture check
# Architecture check passed: no violations.
```

自分のワークスペースで始める:

```sh
cargo architecture init     # architecture.contract.json を生成
cargo architecture check    # 終了コード: 0 正常、1 違反、2 設定/解析エラー
cargo architecture check --strict  # 未解決の解析をエラー扱いにする
```

## 契約ファイル

ワークスペースの `Cargo.toml` と同じ階層に `architecture.contract.json` を置く。
詳細は [docs/contract-reference.md](docs/contract-reference.md)、機械可読スキーマは
[schemas/architecture-contract.schema.json](schemas/architecture-contract.schema.json)。

## ルール

| ID | 意味 | 重大度 |
|---|---|---|
| AA-RS-001 | 許可されていない crate 依存 | error（dev/build 依存は warning） |
| AA-RS-002 | 許可されていない module 依存 | error |
| AA-RS-003 | 禁止 API の使用（alias を透過） | error |
| AA-RS-004 | どの層にも属さない crate/module | `unclassified.mode` に従う |
| AA-RS-005 | 許可されていない外部 crate | error |
| AA-RS-006 | ポリシー違反の `unsafe` 使用 | `unsafe_policy.mode` に従う |
| AA-RS-008 | 解析が不完全（glob import、マクロ、parse 失敗） | warning（`--strict` で error） |
| AA-RS-009 | 契約の矛盾（allow と deny の衝突、自己 deny、存在しない層参照） | error |
| AA-RS-010 | 死規約（一致しない allow ルール） | warning（`--strict` で error） |
| AA-RS-011 | module 依存循環 | error |
| AA-RS-012 | 未使用の例外（死例外） | warning（`--strict` で error） |
| AA-RS-013 | 契約の改ざん（弱体化した規約） | warning（`--strict` で error） |

正準のタイトル・重大度・説明は
`crates/architecture-analyzer/src/diagnostic.rs`（`RULE_REGISTRY`）に定義する。
AA-RS-007 は意図的に未割当。

## リポジトリ構成

```text
crates/architecture-contract  契約モデルと検証（ワークスペース内依存なし）
crates/architecture-analyzer   cargo グラフ + syn 解析 + ルール + 出力
crates/cargo-architecture     `cargo architecture` CLI（配線のみ。解析ロジック禁止）
schemas/                      契約ファイルの JSON Schema
examples/quickstart           最小の実行可能サンプル
tests/fixtures/               結合テスト用ワークスペース
docs/                         ルール対応表、制約、リファレンス
```

本ワークスペースは自身の層構造を自身に適用している（ルートの `architecture.contract.json`）。
contract ← analyzer ← cli、`unsafe` 禁止、未分類禁止。

## 開発

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

貢献方法は [CONTRIBUTING.md](CONTRIBUTING.md) を参照。

## 開発支援

本プロジェクトが役に立つと感じた場合、[GitHub Sponsors](https://github.com/sponsors/mao2009) から任意でメンテナンスを支援できます。

支援は完全に任意であり、ライセンス（MIT）の変更、有償機能や支援者限定機能の提供、SLA や対応保証を伴うものではありません。

## ライセンス

MIT — [LICENSE](LICENSE) を参照。
