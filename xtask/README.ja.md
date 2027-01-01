# xtask

[English](README.md)

`xtask`は、platform固有shell scriptよりRustで表現しやすいrepositoryのbuild操作を
まとめます。developer/CI用utilityであり、LSPのruntime dependencyではありません。

## Command

### build-core-library

```sh
cargo run -p xtask --locked -- build-core-library
```

必須の[`core-library`](../core-library/README.ja.md) guestをbuildし、次へ出力します。

```text
artifacts/core-library.wasm
artifacts/core-library.sha256
```

LSP と REPL は `bundled-core` を通して同じコンポーネントを埋め込みます。
ビルド時にコンポーネントと生成元のファイルを上記のハッシュ値と照合します。
生成元を変更したときや生成が中断されたときは、上記のコマンドを再実行してください。

### build-test-components

```sh
cargo run -p xtask --locked -- build-test-components
```

test専用guest componentをbuildします。現在の出力は次のとおりです。

```text
artifacts/catalog-data-addon.wasm
artifacts/dynamic-syntax-addon.wasm
artifacts/effect-addon.wasm
artifacts/expression-data-addon-a.wasm
artifacts/expression-data-addon-b.wasm
artifacts/matching-addon.wasm
artifacts/function-addon.wasm
artifacts/type-parser-addon.wasm
artifacts/text-macro-addon.wasm
artifacts/tree-macro-addon.wasm
artifacts/ast-macro-addon.wasm
```

parser hostのintegration testがこれらのartifactを埋め込みます。
`catalog-data-addon` はguestからSSG Catalog Data importを実際に呼び出すfixtureです。

## Component build pipeline

両commandは共通の`ComponentSpec` pipelineを使います。

1. `wasm32-unknown-unknown`向けにCargoを実行する
2. workspaceの最適化済み`core-library` profileを使用する
3. `CARGO_TARGET_DIR`を尊重し、CoreLibraryは`core-library-component`、
   9つのtest packageの一括buildは`test-components`を使う。
   expression-dataの2 variantは共通の`expression-data-addon-component`で順番にbuildする
4. raw core Wasm moduleを読む
5. `wit-component::ComponentEncoder`でcomponent metadataを埋め込む
6. encode済みComponentを検証する
7. 内蔵の parser-addon に対して公開名の集合と入出力の型を検査する
8. 同じディレクトリに作成した一時ファイルで成果物をアトミックに置き換える

CoreLibrary の生成では、コンパイル前に以前のハッシュ値を無効にします。
エンコードが成功したら、新しいハッシュ値を先に書き込みます。
両方のハッシュ値が現在のファイルと一致したときだけ同梱できます。

必要なexport:

- `addon`
- `semantic-transfer`
- `hooks`
- `text-macro`
- `tree-macro`
- `ast-macro`

build失敗、metadata欠落、不正Component、異なるexport setがある場合、artifactを配置する前に
taskが失敗します。

## 前提

guest targetを一度installします。

```sh
rustup target add wasm32-unknown-unknown
```

生成artifactは意図的にGit管理外です。CIはworkspace testより前に再buildします。

## Test componentの追加

実guest fixtureが必要になった場合:

1. crateをworkspaceへ追加する
2. [skript-addon-sdk](../skript-addon-sdk/) に依存する
3. SDK のバインディングとエクスポート用マクロを使う
4. package、module、artifact、display nameを持つ`ComponentSpec`を追加する
5. 適切なbuild commandへ追加する
6. artifactを埋め込むintegration coverageを追加する
7. CIのbuild stepを`cargo test`より前に置く

`component::validate`を迂回しないでください。native guest testだけでは、生成fileが正しい
Componentであり、期待したworld exportを持つことを証明できません。

## テスト

```sh
cargo test -p xtask --locked
cargo run -p xtask --locked -- build-core-library
cargo run -p xtask --locked -- build-test-components
```

build command自体が重要なintegration checkです。workspace全体のtestでは、すべてのconsumerが
出力artifactを埋め込み、instantiateできることを確認します。

## ビルド生成物の再利用

プラットフォームとツールチェーンの環境ごとに、既存の `CARGO_TARGET_DIR` を共有します。
リビジョンや呼び出し元の作業ディレクトリが変わっても再利用し、検証ごとの target を
作りません。`xtask` がその target から派生させる component 用の配置は維持します。
Cargo のファイルロックと環境のビルドガードを守り、実行中サーバーが使う生成物を
削除しません。導入済み実行ファイルを置き換える前に、現行版と検証済みの復元用コピーを
保持します。

## 外部ゲスト

ネイティブの xtask は [SDK の WIT](../skript-addon-sdk/wit/) を内蔵します。
作者は実行ファイルと [SDK の利用例](../skript-addon-sdk/) を使って本体の外でビルドできます。

```sh
xtask componentize input.wasm output.wasm
xtask check-component output.wasm
```

前者はモジュールを component に変換し、検証後に出力を置き換えます。後者は既存の
component を検査します。使わない import は省略できます。未知の必須 import と
関数の型違いは拒否します。[パッケージと実ホストの試験手順](README.md#external-guests)
では Python 3.12 以降を使い、通常名と別名の独立したプロジェクトを作成します。
