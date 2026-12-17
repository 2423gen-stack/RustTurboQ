# Security Policy / セキュリティポリシー

## Supported Versions / サポート対象バージョン

| Version | Supported |
| :--- | :---: |
| `0.2.x` | ✅ |
| `< 0.2.0` | ❌ |

## Reporting a Vulnerability / 脆弱性の報告方法

- **公開 Issue に未修正の脆弱性詳細や Exploit を投稿しないでください。**
  Do **not** open a public GitHub issue for security vulnerabilities.
- GitHub リポジトリの **Security -> Report a vulnerability (Private Vulnerability Reporting)** 機能を通じて非公開でご報告ください。
  Please report security issues privately via GitHub's **Private Vulnerability Reporting** feature on this repository.

## CI & Supply-Chain Safety Policy / サプライチェーン・PR安全方針

- 本リポジトリは依存クレートを極小（`serde` / `serde_json` のみ）に保ち、不要なネットワーク通信や外部バイナリ自動取得を一切行いません。
- Fork PR からの悪意ある `build.rs` / マクロ実行リスク（CI 任意コード実行・トークン漏洩）を排除するため、自動トリガー型の GitHub Actions ワークフローを排除し、メンテナによるローカル隔離環境でのコード監査後にのみ検証・マージを行います。
