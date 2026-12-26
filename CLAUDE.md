# CLAUDE.md

Follow [AGENTS.md](AGENTS.md).

- `main` への直接コミット・直接pushは禁止。
- 作業ブランチとPull Requestを利用する。
- ブランチ名は `feature/<topic>` / `fix/<topic>` / `docs/<topic>` / `chore/<topic>`。
- 検証は [verify スキル](.agents/skills/verify/SKILL.md) に従い、コミット・PR 作成前に `scripts/verify.sh` を実行する。
- アプリの実装はRustへ一本化済み。TypeScript実装やNode用ランタイム依存を再導入しない。
