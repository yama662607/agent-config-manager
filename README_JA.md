# agent-config-manager

[English](README.md) · [Rust移行メモ](docs/rust-migration.md) · [差分確認・復元・検証の詳細](docs/native-workflows.md)

`acm` は Claude Code・Codex・Antigravity・Grok・DeepSeek Harness の MCP サーバー、スキル、プラグインを管理するツールです。CLIと対話型TUIは同じRust実装を使います。プロバイダーの設定ファイルを直接扱い、カタログには再利用する定義とディレクトリ一式を保存します。

## インストール

このチェックアウトのRust版を使う場合:

```sh
cargo install --path . --locked
acm --version
```

ネイティブ実行ファイルにはNode.jsは不要です。npmの起動スクリプトと開発用の配布スクリプトにはNode.js 20以上が必要です。MCPサーバー自身がNode・Python・uvなどを必要とする場合は別途用意してください。

リリースCIはmacOS・Linux・Windowsのx64/arm64バイナリ、チェックサム、npmパッケージを作成します。公開後は次のコマンドでインストールできます:

```sh
npm install -g @yama662607/agent-config-manager
```

旧版 `@yama662607/agent-config-sync` 0.4.6 の `acsync` は、新版では `acm` というコマンド名になりました。新しいカタログと各プロバイダーの設定を確認するまで、旧版の `~/.acsync` は残してください。新版をnpmで取得できない場合は、上記のソースビルドを利用してください。

## スコープと設定

| スコープ | オプション | 動作 |
| --- | --- | --- |
| プロジェクト | 省略時、`--project` | 現在地から最寄りのGit・ネイティブ設定ルートを探索。独立したディレクトリでも利用可能 |
| ホーム | `--home`、`-H`、`--allow-home` | ユーザー全体のプロバイダー設定を操作 |
| カタログ | `--catalog`、`-g`、`--global` | 再利用する定義を管理 |

ホームディレクトリから実行する場合は `--home` を明示します。ネイティブプラグイン操作の既定はホームです。プラグインのプロジェクトインストールに対応するのはClaudeです。

`--targets claude,codex`、`-t all` で対象を選択します。短縮名は `c`=Claude、`x`=Codex、`a`/`g`/`agy`=Antigravity、`k`=Grok、`s`/`ds`/`dsh`/`deepseek`=DeepSeek Harnessです。`~/.acm/config.toml` で既定値を変更できます:

```toml
catalog_dir = "~/Code/my-agent-catalog"
default_targets = ["claude", "codex"]
# discovery_roots = ["~/Applications", "~/Library/Application Support/Claude"]

# PATHを変えずにネイティブCLIを明示する場合
# [provider_commands]
# codex = "/path/to/codex"
```

ネイティブCLIの優先順位は `ACM_CLAUDE_BIN` / `ACM_CODEX_BIN` / `ACM_ANTIGRAVITY_BIN` / `ACM_GROK_BIN` / `ACM_DEEPSEEK_BIN` → `provider_commands` の該当項目 → PATH上の通常コマンド（Antigravityは `agy`）です。プラグイン操作とClaudeのホームMCP委譲に適用し、MCP定義自身の起動コマンドには影響しません。

カタログの優先順位は `ACM_CATALOG_DIR` → `catalog_dir` → `~/.acm` です。対象の設定がなければ5つの標準プロバイダーを選択します。壊れた設定はエラーとして報告します。

Claude と Codex の別アカウントは、任意のプロファイルとして追加できます。

```toml
[[profiles]]
id = "claude-work"
provider = "claude"
display_name = "Claude Work"
short_code = "cp"
tui_key = "P"
home_dir = "~/.claude-work"

[[profiles]]
id = "codex-work"
provider = "codex"
display_name = "Codex Work"
short_code = "xt"
tui_key = "T"
home_dir = "~/.codex-work"
```

`--home -t claude-work` で個別に選択でき、`default_targets` に ID を追加するか、`-t all` で全プロファイルを選択できます。プロファイルが1つ以上ある場合、標準の Claude・Codex は既定の場所（`~/.claude` と `~/.claude.json`、および `~/.codex`）を使います。プロファイルが0件の場合は、それぞれ `CLAUDE_CONFIG_DIR`・`CODEX_HOME` を参照します。パスは絶対パスまたは `~/` から指定し、`mcp_config`、`skills_dir`、Claude の `plugins_dir` で既定の場所を変更できます。Claude CLI で選択できない MCP・プラグインパスへのネイティブ操作はエラーになります。プロジェクトの MCP・スキルは同じプロバイダーのプロファイル間で共有されるため、1回だけ変更します。`doctor` はプロジェクトからの実行時も既定で登録プロファイルのホームのリンクを検査します。`--home doctor` はホームの MCP 設定も検査します。同じプロバイダーの実体またはリソースパスを共有する ID を複数選択するとエラーになります（シンボリックリンク経由を含む）。

## MCPサーバー

```sh
acm mcp list
acm mcp add example --command echo --arg hello --targets codex
acm mcp add remote --url https://example.com/mcp --targets claude --home
acm mcp add local --local ./my-mcp --targets codex
acm mcp add tool --from-package @example/mcp-server --targets claude
acm mcp edit example --args '["updated"]' --env MODE=demo --targets codex
acm mcp disable example --targets codex
acm mcp enable example --targets codex
acm mcp show example --targets codex --json
acm mcp remove example --targets codex
```

追加時はカタログにも登録します。`--no-register` で登録を省略できます。`--arg` と `--env KEY=VALUE` は複数指定可能です。`--args` は文字列配列のJSON、`--cwd` は作業ディレクトリを受け取ります。`--local` は `package.json` / `pyproject.toml` から起動方法を組み立てます。

```sh
acm mcp update example --targets codex   # カタログの定義を配置
acm mcp adopt example --targets codex    # 指定した1プロバイダーの定義をカタログに保存
acm mcp list --catalog --search example
acm catalog mcp show example             # 従来のコマンド形式も利用可能
```

`mcp add/edit/remove/enable/disable/update/adopt` は `--dry-run` に対応します。変更先と機密値を伏せた変更前後の定義を表示し、ファイル更新やプロバイダーコマンドの実行はしません。更新は無効状態を保持し、カタログとの対応が曖昧な定義を推測で変更しません。

状態には `synced`、`differs`、`disabled`、`inline`、`plugin`、`missing` を表示します。設定に含まれる無関係な項目とTOMLコメントを保持します。ClaudeのホームMCPは `claude mcp` 経由で変更します。Claude/Antigravityで無効化した定義はマシン側に保存し、再有効化時に復元します。

## スキル

```sh
acm skill import ./my-skill --catalog
acm skill install https://github.com/example/skills/tree/main/skills/my-skill --catalog
acm skill add my-skill --targets claude,codex
acm skill import ./my-skill --no-catalog --targets codex
acm skill add notes --file ./notes.md --targets claude
acm skill search coding
acm skill list --all --json
```

ディレクトリの取り込みとGitHubからのインストールでは、スクリプトなどの補助ファイルと実行権限を保持します。既存の取り込みを置き換えるには `--force` が必要です。GitHubソースにはコミット情報を記録します。ダウンロードには利用可能な `gh` を優先し、公開HTTPSを代替に使います。

プロジェクトはコピー、ホームはリンクが既定です。`--copy` / `--link` で変更できます。Grokにはカタログのスキルディレクトリを `skills.paths` として登録するため、そのディレクトリ全体が探索対象になります。不要なスキルは `skill disable <id> -t grok` で除外します。`--no-catalog` は対象プロバイダーへ直接配置します。

```sh
acm skill link ./my-skill --as development-skill
acm skill link ./my-skill --distribute --home --targets claude
acm skill unlink development-skill
acm skill update my-skill --targets codex
acm skill rename my-skill renamed-skill --targets claude,codex
acm skill validate ./my-skill
acm skill meta renamed-skill --pin --category coding --tags rust,cli
acm skill list --catalog --pinned --category coding
acm skill outdated renamed-skill
acm skill update renamed-skill --catalog
```

`skill update` は最後に配置した内容と現在のコピーを比較します。配置後の編集や、baselineがない旧コピーの内容が異なる場合は `--force` が必要です。`--copy` / `--link` を明示しても保護を迂回しません。既存コピーの置き換え前に、補助ファイルと権限を含む完全なバックアップを保存します。カタログと一致する旧コピーは、置き換えずにbaselineを記録できます。カタログスコープでは記録したローカル/GitHubソースから更新します。forked指定のスキルは `--force` がない限り更新しません。リネームは名前の衝突を拒否し、配置先の編集内容・baseline・復元履歴を保持します。

`remove` / `disable` は配置先から取り除きます。カタログを削除するのはカタログスコープを指定した場合です。カタログにないスキルを後で復元したい場合は、削除前にimportしてください。

```sh
acm skill update my-skill --targets codex --dry-run
acm skill update my-skill --targets codex --force
acm skill backups my-skill --targets codex --json
acm skill restore my-skill BACKUP_ID --targets codex --dry-run
acm skill restore my-skill BACKUP_ID --targets codex
```

復元はスキル名・プロジェクト/ホーム・対象プロバイダーを照合し、対象を1つに指定して実行します。バックアップ作成後の変更があれば `--force` が必要です。復元前のコピーも保存し、`undoBackupId` で復元操作を戻せます。復元先のリンクをたどることはありません。baselineと履歴は権限を制限した `~/.acm/skill-state/` に置き、公開カタログへ含めません。すべての削除を自動保存する機能ではありません。

スキルの `add/import/install/update/enable/disable/remove/link/unlink/rename/restore` は `--dry-run` に対応します。コピーの差分は追加・変更・削除するパスと競合を表示し、本文を出力せず、カタログ・配置先・履歴を変更しません。GitHubインストールやカタログ更新のpreviewは一時領域へソースを取得するため、ネットワークを使う場合があります。未対応の組み合わせはエラーになります。[詳細](docs/native-workflows.md)も参照してください。

## プラグイン

```sh
acm plugin scan
acm plugin discover --root ./downloaded-plugins
acm plugin import ./my-plugin --as my-plugin
acm plugin add ./plugin-development-repo
acm plugin show my-plugin --json
acm plugin convert my-plugin --dry-run
acm plugin convert my-plugin --assemble-only
acm plugin install my-plugin --targets claude,codex
acm plugin update my-plugin --dry-run
acm plugin update my-plugin
acm plugin uninstall my-plugin --targets claude,codex --keep-skills
```

importはプラグイン全体をコピーし、addは開発元へリンクします。変換ではマニフェスト、スキル、コマンド、フック、エージェントなどを保持し、旧版が分離したスキルも戻します。プロバイダー固有の項目も残しますが、各プロバイダーが利用する項目は異なります。

convertはローカルマーケットプレイスを構築・登録します。`--assemble-only` は構築だけ行います。installは各プロバイダーのネイティブCLIを呼び出します。失敗は非ゼロ終了で報告します。複数プロバイダーへの処理は順番に行い、途中で失敗した場合も、先に成功したインストールと記録は残ります。

```sh
acm plugin snapshot
acm plugin scan --diff
acm plugin discover --import
acm plugin repair
acm plugin repair --apply
acm plugin doctor
acm plugin unlink my-plugin
```

updateは記録したアプリ由来の情報を根拠に、移動したアプリ内のソースを再探索します。通常のローカルソースが消えた場合は同名の別ソースへ切り替えず、エラーにします。移転先は `plugin import /new/path --as my-plugin --force` で明示的に登録してください。判定可能な旧バージョンへの巻き戻しは `--force` がなければ拒否します。IDを省略するとカタログ内を確認します。repairは不足するファイルだけを補います。unlinkはアンインストール済みの開発リンクが対象です。状態表示はACMで成功したネイティブインストールの記録を利用します。既存のプロバイダーセッションでは再起動が必要な場合があります。

```sh
acm plugin verify my-plugin --targets claude,codex --json
acm plugin verify my-plugin --targets claude,codex --reconcile
acm plugin list --verify --targets claude,codex --json
acm status --home --verify --targets claude,codex --json
acm plugin compatibility my-plugin --targets all
```

verifyはネイティブCLIへ問い合わせ、ACMの過去の記録と現在の `installed`・`disabled`・`missing`・`unknown` を区別します。`--reconcile` は明確な観測結果だけをACMの記録へ反映し、インストールや削除はしません。CLI不在・失敗・未対応の出力・識別の曖昧さはunknownとして非ゼロ終了します。インストールの存在と有効状態は別で、`enabled: null` はCLIから確認できないことを示します。

compatibilityは保持する各機能の対応根拠をプロバイダー別に示し、convertのpreviewにも含めます。2026-09-05に、スキルだけを含むローカルプラグインを隔離環境で検証し、Claude Code 2.1.261・Codex 0.149.0・Antigravity 1.1.27・Grok 1.0.5でインストール・一覧・削除が成功しました。Claude/Codexは識別と有効状態を確認でき、Grokは有効状態、Antigravityは一覧からの取得元の識別に限界がありました。フック・MCP実行・認証付きアプリ連携・任意のスキル実行まで保証する検証ではなく、未検証機能はunknownです。[実CLI検証記録](openspec/changes/harden-native-workflows/live-provider-verification.md)に詳細があります。

## 診断とカタログ公開

```sh
acm doctor --offline --targets codex
acm doctor --strict --json
acm doctor --fix
acm scan --dry-run
acm scan
```

doctorは設定の構文、リンク切れ、起動コマンド、作業ディレクトリ、移植性、差分をローカルで確認します。警告も終了コードへ反映したい場合は `--strict` を指定します。`--fix` はリンク切れを取り除きます。壊れた設定を空のファイルで置き換える処理は行いません。

カタログの `PUBLIC.txt` に `skill/my-skill`、`mcp/example`、`plugin/my-plugin` のように公開する資産を1行ずつ記載します。

```sh
acm catalog publish --dry-run
acm catalog publish --to ./public-catalog-checkout --commit
```

`dist-public` へのステージング前に秘密情報と個人の絶対パスを検査します。公開先には変更のないGitチェックアウトを指定します。既存の無関係なファイルは保持します。`--commit` はローカルコミットだけを作成し、pushはしません。`publish/bundle` の追加ファイルも同じ検査を受けます。

## TUIと開発

プロジェクト内で `acm` を起動します。全プロジェクトで使いたい場合は `acm -H` でホームを開きます。最初に画面上部の範囲を確認してください。

### スキルの管理

| やりたいこと | 操作 |
| --- | --- |
| 配布先を横に並べる | `m` で一覧と表を切替。`[` と `]` で列を移動します。`−` は未配布です。 |
| 説明から探す | `/` で名前と説明を検索。空白で区切った語をすべて含むスキルが残ります。 |
| まとめて管理する | 一覧の `Space` で選択し、`→` で追加、`u` で更新、`d` で解除へ進みます。配布先を選び、`Enter` で確認して `y` で反映します。 |
| セットを作る | 選択中に `s` を押し、名前を入力して `Enter`。同名の場合は上書き前に確認します。 |
| セットを使う | `l` で開き、`↑↓` と `Enter` で選択を置き換えます。配布先はその都度選びます。セット一覧で `d` を押すとセットだけを削除できます。 |
| 履歴を見る・戻す | `h` で開き、`z` で直近の未取消操作の対象を確認し、`y` で取り消します。 |
| マウスで操作する | 行やチェック欄、配布先、画面上部のボタンをクリックできます。ホイールで一覧を移動し、詳細や確認画面では本文をスクロールします。 |

更新は変更のあるコピーが対象です。確認画面の `−` は削除行、`+` は追加行です。長い差分は省略し、バイナリや64 KiBを超えるファイルはファイル単位で表示します。リンクは配布元の変更を直接参照します。確認後に内容が変わった場合や、配布先に独自の編集がある場合は、該当する更新を止めます。

TUIで行ったスキルの配布・更新・解除を、範囲ごとに直近100操作まで記録します。一括操作は1回として扱い、変更済みの項目だけを逆順で戻します。操作後に編集されたコピーなどは上書きせず、結果を項目別に表示します。CLI、外部エディター、診断、MCP、プラグインの操作は取り消しの対象外です。

セットと範囲・タブ別の検索語、絞り込み、選択位置、表の表示設定は `~/.acm/tui.json`、履歴は `~/.acm/tui-history.json` にローカル保存します。タブや範囲の切替時と通常終了時に表示設定を保存します。未確定のチェックは復元しません。

**複数のスキルをまとめて配布する**

1. スキル一覧で `Space` を押してチェックします。`a` で表示中のカタログスキルを全選択・解除できます。検索や絞り込みを変えても選択は残ります。タブや範囲を変えると選択は消えます。
2. `→` で配布先へ進み、`Space` で複数のエージェントを選びます。`a` で追加可能な配布先をまとめて選べます。
3. `Enter` で配布先ごとの追加分を確認し、`y` で反映します。`Esc` で選び直せます。

一括配布では配布済みのスキルを維持します。Grok の初回登録で未選択のスキルも有効になる場合は、Grok を一括配布から除外します。

**スキルを1つだけ編集する場合は、一覧でチェックを付けずに進みます。**

1. `/` を押し、名前の一部を入力して `Enter`。候補が複数あれば `↑↓` で選びます。
2. `→` で配布先へ移り、`↑↓` でアプリやプロファイルを選びます。狭い端末では画面が切り替わります。
3. `Space` で `[ ]` を `[x]` にします。もう一度押すと元に戻ります。複数の配布先を選べます。
4. `Enter` で変更点だけを確認します。`Esc` で選び直せます。`y` で反映し、結果を `Enter` で閉じます。

既存のチェックを外すと解除予定になります。スキルの解除で配布先のフォルダごと削除される場合があります。プロジェクト内で設定を共有するプロファイルはスキルとMCPで1つにまとめて表示します。

| 操作 | キー |
| --- | --- |
| 一覧・配布先の移動 | `↑↓→←` または `Ctrl+P/N/F/B`。先頭・末尾は `Ctrl+A/E`、前後のページは `Alt+V` / `Ctrl+V` |
| 種類・範囲 | `Tab` / `Shift+Tab` または `1`〜`4`。プロジェクトから起動した場合は `H` でホームと切替 |
| 検索・絞り込み | `/`、`Ctrl+S/R` で検索、入力中の `Ctrl+S/R` で次・前の候補。`f` で絞り込み。タブごとに保持 |
| 検索中の編集 | `Ctrl+B/F` で1文字、`Alt+B/F` で単語移動。`Ctrl+U/K` で左側・右側を削除、`Ctrl+W` で前の単語を削除 |
| 詳細・結果 | `i` で詳細、詳細では `Ctrl+N/P` で下・上に1行、`J/K` で5行スクロール、`!` で結果、`Ctrl+L` で再読込 |
| 戻る・ヘルプ・終了 | `Esc` / `Ctrl+G` で戻る。未反映の選択は破棄前に確認。`?` で操作方法、一覧で `q` で終了 |

スキルとプラグインは `u` で更新、`d` で一括解除の確認を開きます。診断での `Space` は非表示の項目も含む修復の確認です。`e` は外部エディターを開き、保存で反映します。自動処理には明示的なコマンドと `--json` を使います。

MCP/スキルのプロバイダー一覧JSONは従来の `servers` / `skills`、`projectRoot`、`totalCount`、`enabledCount` を含む形式です。カタログ一覧は配列です。

`--json` では引数・実行エラーも1つのJSON文書と非ゼロ終了コードで返します。複数対象への変更は `results` に対象ごとの結果を残し、成功済みの変更を保持して `retryTargets` を示します。複数資産の操作では `retryResources` を示す場合もあります。途中成功は内側のdetailも確認してください。`--verbose` はバージョン・スコープ・対象・カタログ情報をstderrへ追加し、stdoutのJSONを壊しません。TUIでも失敗・部分成功と外部エディターの終了エラーを表示します。

## 開発と検証

Bash、安定版 Rust と rustfmt・Clippy、テスト用の Python 3、配布用の Node.js と npm を使います。ローカルと CI は同じスクリプトで検証します。

```sh
scripts/dev.sh run --help
scripts/dev.sh fmt
scripts/verify.sh case environment_test fixture_restores_environment_after_unwinding
scripts/verify.sh test --test migration_test invalid_skill_metadata
scripts/verify.sh check     # 整形・Clippy・Rust テスト・配布構成・公開前検査
scripts/verify.sh smoke     # ビルド・パッケージ作成・展開・ランチャーの実行
scripts/verify.sh           # CI と同じ検証一式
```

テストの選択方法は `scripts/verify.sh --help`、変更ごとの検証観点は [verify スキル](.agents/skills/verify/SKILL.md) にまとめています。

テストはホームとカタログを隔離し、プロバイダーのテスト用CLIを使います。アプリ本体はRustだけで動作します。`bin/` と `scripts/` のJavaScriptは起動・配布専用です。

MIT License: [LICENSE](LICENSE)
