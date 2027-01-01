# Parser WASM ABI

ABI **32 / WIT 0.50** adds readonly, source-bound macro declarations and lazy
unavailable-binding queries on an invocation-scoped Tree lease. A typed Tree
macro result reports unevaluated dependencies without pretending they are known
values. Host, Core and all addons must be rebuilt together; ABI31 / WIT0.49
Components are incompatible. Capture schemas and the 20M per-call fuel budget
are unchanged. See [macro dependencies](docs/macro-dependencies.md).

以前の **ABI 31 / WIT 0.49** では、次の契約が追加されました。`semantic-transfer` guest export と、任意の
`parser.semantic-transfer` v1 capability を追加しました。現在の完全な公開型上限について、
読取結果・元変数への書戻しと事後状態・他のbindingへの作用・コピー先の保存結果を分けます。
host・Core・全addonを揃えて再buildしてください。ABI 30との混在は拒否します。
capabilityを宣言しないaddonもexportは実装し、`None`を返します。
[契約・適用範囲・上限](../docs/semantic-transfers.md)を参照してください。

ABI 30 / WIT 0.48では、source単位の有界な準備処理と入れ子JSON pagingを追加しました。
[source preparation](../docs/source-preparation.md)の世代・失効・予算の契約も引き継ぎます。

ABI 28 / WIT 0.46 では、manifest の `incremental-body-handler-subscriptions`、`incremental-body-subscriptions` と
`parser.incremental-structure-body` v1 を追加しました。旧WIT／ABIとは互換性が
ないため、componentを揃えて再buildしてください。空listは再利用しません。
全providerのbody-localな経路選択の保証と、未採用・不一致も含めた全要求の明示が必要です。

hostは、位置・現在context・読み取り専用State依存・閉じたreceipt graphを
検証できるTrigger bodyを再利用します。入れ子のSection ownerには、実enter時の
proposal、完全なpreorder・parent・attemptの一致、現在の消費済みresourceの被覆を
追加で要求します。再生する準備情報はdata-onlyで、古いopaque resourceやState deltaは
移植しません。関数lookup、AdditionalParseの試行、未知のresourceや書き込みは通常解析へ戻します。
header、宣言登録、ExitBody、最後のsource／forest証明は毎回実行します。
Coreのregistered-expression経路は、ExprEntities・ExprSets・SimpleLiteral・ExprEntityを個別に監査した範囲だけが対象です。ExprEntityはcaptureのrouting・共通処理・Rejectを含むinvocation全体を対象にし、Rejectだけで省略可能とは判断しません。条件付き宣言は共通の前後処理も含めて保証し、一致するtargetのhandlerがすべて認証されている必要があります。静的identityが不明な経路やDynamicHandlerを宣言したcomponentは通常解析へ戻します。一般的な高速化は保証しません。
`HookCall.origin`で実行と再利用を区別し、採用された意味traceを実Wasm呼出し数と混同しません。

[English](README.md)

`parser.default-expression` capabilityは既存のsubscription、selector、metadata、
transaction contractへ型付き省略captureのproviderを追加します。
[DefaultExpression Addonガイド](../docs/default-expressions.ja.md)を参照してください。

`parser-wasm` は Wasmtime で CoreLibrary とアドオンを実行し、
`skript-addon-sdk` の ABI の型と互換性検査を再公開します。

Skriptの構文patternや`.sk` sourceそのものは解析しません。型付きparser dataの転送、
hook呼び出し順序、resource limit、採用されたcomponent side effectのtransaction管理を
担当します。

## Feature mode

defaultの`host` featureは、Wasmtime、永続化、URL処理、LSPで使用する`syntaxes`統合を
有効にします。

```toml
parser-wasm = { path = "../parser-wasm" }
```

ゲストには [skript-addon-sdk](../skript-addon-sdk/) を使います。ホストは同じ SDK の WIT からバインディングを生成し、ABI と能力の判定を共有します。

## WIT contract

WIT packageは`nlaocs:skript-parser-addon@0.52.0`です。`parser-addon` worldはhost serviceを
importし、guest実装をexportします。ここでいうWIT package versionはRust crateやcomponentの
versionとは別です。workspaceの両crateは現在`0.1.0`で、CoreLibraryの`component-version`には
crateの`CARGO_PKG_VERSION`が使われます。

Guest export:

- `addon`: static manifestとhost profileのnegotiation
- `semantic-transfer`: 現在の完全な型上限に対する有界なdata-only変換
- `hooks`: parser stageの観測、変換、override
- `text-macro`: virtual UTF-8 source textに対するedit
- `tree-macro`: losslessなindentation-based RawTreeに対する対象指定edit
- `ast-macro`: parse済みAST arenaの置換

Host import:

- `addon-data`: component・binary・schema・identityに結び付いた不変の入力
- `catalog-data`: SSGの全read-only document、ID lookup、型関係query、Skript互換の継承距離
- `state-store`: compare-and-swapとprefix scanを備えたscope付きkey/value storage
- `tree-data`: invocation単位のimmutable Tree viewに対する上限付きquery
- `dynamic-syntax-registry`: syntax definitionの追加、override、削除

parser payloadはWITのrecordとvariantです。semantic metadataやoperation parametersにはprovider所有の
version付きJSONを使い、`catalog-data`はopaqueなSSG source bytesも返します。Tree macro入力はinvocation単位の参照とtarget headerを持ち、
`tree-data`でimmutable viewを読みます。生成treeとASTは再帰しないnode ID arenaで表現します。

## 互換性

各manifestはdiagnostic用のcomponent IDとcomponent versionを公開します。

package versionはWITのshapeを示します。Text editのanchor追加で0.1.0から0.2.0へ、
lossless RawTreeと対象指定TreeEditの追加で0.3.0へ、型付きpattern matching scope、path、
status、spanの追加で0.4.0、Expression leaf request/candidateの追加で0.5.0、型付きEffect
lifecycle candidate/failureの追加で0.6.0、登録Expressionのmatch後の意味解決追加で0.7.0、
componentが解決する登録Expression classの宣言追加で0.8.0へ変わりました。
汎用registered syntax handler、意味付きCondition/Effect capture、Section lifecycleの追加で
0.9.0へ変わり、登録propertyのcomponent axis情報追加で0.10.0、有限type literal候補の追加で
0.11.0へ、構造化type literal metadataで0.12.0へ、SSG supplier metadataのExpression type option追加で
0.13.0へ変わりました。runtime profileとopen parser result graphで0.15.0、leaf候補から解析済みchild rootを
参照するhost tokenで0.16.0、child node kindとparser IDの明示で0.17.0、SSG ID hook target、
PatternRef routing、宣言的selector、`NotApplicable`で0.18.0へ変わりました。Structure lifecycle、
EntryValidator結果、Structure scoped context、body RawTree、SSGの完全なread-only source access、
host側の型関係queryの追加で0.19.0、Skript互換のJava共通型query追加で0.20.0、typed dynamic Structure登録の追加で0.21.0へ変わりました。
登録semantic handlerの複数targetとdynamic handler照合の追加で0.22.0へ変わりました。
汎用semantic payloadとSSG由来contractの拡張で0.24.0まで進み、host側の継承距離query追加で0.25.0、
正規化済みexperiment catalogへの直接アクセス追加で0.27.0へ、schema version付きpublic
Expression dataと編集可能なsemantic envelopeの追加で0.28.0へ、providerが指定するExpression leaf timing、
完全なactive Type metadata、parser-class targetの追加で0.29.0へ、構造化されたType parserの
unresolved結果追加で0.30.0へ、runtime Type parser登録metadataの追加で0.31.0へ、
host側で索引化するruntime Type pattern照合の追加で0.33.0へ、read-onlyな構造化Section scope stackの
追加で0.33.0へ、hygiene付きAST macroの追加で0.34.0へ、型付きdefault provider、capture状態、
implicit summary、索引化ClassInfo検索の追加で0.35.0へ、型付きDefaultExpression descriptorの
追加で0.36.0へ、SSG runtime snapshot capabilityの追加で0.37.0へ、host側の
完全一致Alias・BlockData検索の追加で0.38.0へ、構造化Function leaf callの追加で0.39.0へ、
最終ASTと追加解析nodeへのFunction binding投影で0.40.0へ変わりました。
nativeの省略根拠とopt-inのincremental subscription manifest追加で0.41.0へ、
header-local Structure handler契約の追加で0.42.0へ、invocation単位のimmutable Tree access追加で
0.43.0へ変わりました。source preparationで0.48.0、semantic-transfer exportで0.49.0へ変わりました。
利用できないマクロ依存関係の表現で 0.50.0 に、静的な登録計画の追加で 0.51.0 に、式と効果の入力への番号追加で 0.52.0 になりました。manifest の現在の `abi` 値は 34.0 で、
runtime handshakeとして`major.minor`の完全一致が必要です。

各parse contextは、外側から内側へ並ぶread-onlyなSection stackを公開します。frameではcatalog addonと
dynamic registrationを所有するWASM componentを区別します。capture summaryはsyntax identity、
return contract、public schema data、addon metadataを保持し、parser所有stackを書き換えたreplacement
payloadは拒否されます。

Function leaf providerは`expression-leaf-candidate.function`へ型付き`function-call`を
設定します。名前・Definition/Registration ID・宣言順の引数を保持し、各引数は既存の
host-token/root-ID child参照内の連続範囲を所有します。入力名と省略を保持し、全childを
一度だけ所有してFunctionのsource範囲内に収めます。構造の欠落、不正な範囲、他のleaf種別への
Function情報は不正なhook出力として拒否し、providerのstateをrollbackします。
他のleaf種別は`function = none`とし、native側も同じ`FunctionCall`を使います。
このWIT/ABI変更ではCoreLibraryと外部componentの再ビルドが必要です。
WIT 0.40.0で作ったcomponentは、manifestを読む前のinstantiate時に未解決の
`@0.40.0` host importとして拒否されます。現行WITを使いmanifestだけがABI 22.0の
componentは、必要なABI 34.0を示すhandshake診断で拒否されます。
現行WITとSDKを使って再ビルドしてください。manifestのversion変更だけでは移行できません。

### WIT 0.41: 省略の根拠と明示的な再利用契約

`default-expression-info.omission`は、nativeの省略理由`skipped-option`・`unselected-choice`・
`hook-bypassed`と登録pattern内のbyte範囲を持つ任意の`pattern-omission`です。
implicit childの不変の根拠であり、原文のzero-width anchorや要求captureの範囲とは別です。
hookから改変できません。保守的なeditor表示と保存済みliteral実値が利用できない場合については
[DefaultExpressionガイド](../docs/default-expressions.ja.md)を参照してください。

manifestに`incremental-local-subscriptions`を追加しました。空listでは再利用せず、列挙したhookにも
`parser.incremental-local-syntax` v1の明示と、入力・観測Stateだけでdata-onlyな返却値が決まる
契約が必要です。hostは現在の入力/contextと観測依存を検証します。matching・macro・owner選択・
関数lookup・transactionは現在のsourceで実行し、古いASTやState差分を移植しません。
`parser.project-stable-semantics` v1は、文書間の可変Stateや隠れたguest履歴からの独立性を別に約束します。
`parser.epoch-cancellation-restart-safe` v1は、中断したguest Storeの破棄と再初期化を許す別の約束です。
guestのmemory・global・cacheを失っても、同じHostProfileによる決定的なmanifest/initializeで将来の意味を保つ必要があります。
初期化では不変Catalog照会だけを許し、StateStore/dynamic呼出の試行は失敗を無視しても拒否します。外部副作用や隠れた永続履歴にも依存できません。
次の呼出前に古いStoreを破棄し、同じquotaで作り直してmanifest全項目とhandler bindingを照合します。hostのStateStore/registryは保持します。
中断した解析は再試行しません。復帰自体の故障はcomponentを無効化し、復帰中の再取消は復帰待ちのままにします。
未宣言なら正常return後に取消を確認し、fuelと通常deadlineを維持します。これらのopt-inは互いを含意しません。

最終結果の`ast-node.function`と`parse-result-node.function`も同じbindingを保持します。
引数範囲は、そのnodeの`children`配列内の位置でありarena IDではありません。
Grouped自身はbindingを持たず、内側のFunction nodeが所有します。成功Functionにはcall情報が必須です。
Partial/FailedなFunction結果は未確定のcall情報を省略できますが、渡された情報は常に検証します。
AST macroはFunctionの各childを1個で置換するか、整合するbindingを含めてFunction全体を置換します。
document JSONでもnodeごとの`function`にcall情報を公開します。

capabilityはclosed enumではなく、安定した文字列IDと独立した整数versionで表します。
新しいcomponentが未知のcapabilityを記述しても、古いhostがmanifestをliftできます。

- 必須capabilityが存在しない、またはversionが古い場合、初期化を拒否します。
- 任意capabilityが存在しない、またはversionが古い場合、無視します。
- capability IDが空、または重複しているmanifestは不正です。
- hostとguestは同じnegotiation ruleを使います。hostがcomponent manifestを検証したあと、
  guestが`addon.initialize`でhost profileを検証します。

hostはText macro、Tree macro、AST macroをadvertiseし、実行します。CoreLibraryのmanifestは
`parser.hooks`、5つのsyntax parser capability、Tree macro、`parser.state-store`を必須とし、
`parser.dynamic-syntax`とversion 3の
`parser.catalog-data`を任意で利用します。TextとAST macroは必須ではありません。

`addon.initialize`には、読み込んだSSG manifestから作った`RuntimeProfile`も渡します。snapshot、server、
Skript、Minecraft、Javaのversion、language、有効pluginのload orderに加え、manifestのsyntax API、
syntax-kind、alias capabilityが含まれます。`ParserHost::new`は
validation前に`HostConfig::inherit_catalog_runtime`を呼びます。`syntax_catalog`がSSG sourceを持つ場合、
profileで未指定のfield（Skript versionやsnapshot identityを含む）はsourceから自動補完されるため、callerが
同じversionを重複指定する必要はありません。source Catalogも明示的なSkript versionもないdefault configは
CoreLibrary初期化で拒否され、明示したsnapshot identityはsource Catalogと一致する必要があります。
明示したsnapshot capabilityもsource Catalogと一致しなければならず、矛盾するprofileによってlegacy fallbackを
誤って有効化または抑制することはできません。
componentは、Java classやparse markの意味がversion間で変わる構文を、特定のSkript releaseを暗黙の標準にせず
処理できます。CoreLibraryはこのcapability blockも使い、静的Structure handlerが存在しない場合だけlegacyの
top-level syntaxを追加します。

## Open parser request

capture parserは閉じたenumではなく文字列IDを使います。標準routeは`host.expression`、
`host.condition`、`host.effect`で、addon manifestは独自の`parser(...)` targetへsubscribeできます。
hookが`parse-request`を返すと、hostは解析完了後、対応する`parse-result` graph付きで同じhookを再度呼びます。
graph nodeは意味summary、child、mapped span、diagnostic、metadata、version付きopaque addon attachmentを保持します。
Expression summaryにはschema version付きのpublic dataも含められ、各nodeが自分のlistだけを保持します。
完了したresultにはhost所有のtokenが付きます。Expression leaf候補はtokenとroot IDを参照し、再解析や
metadata keyへの依存なしに、そのExpressionをnative child ASTとして所有できます。
continuationにはそれ以前の全roundで得たresultを累積して渡すため、後続requestは複数の先行parseへ依存できます。

nested処理にはround、request、result node、call、recursion quotaがあります。現在実行中と同じrequest keyは
cycle failureになります。request中のwriteは外側候補が採用された場合だけcommitされ、Reject、trap、cancel、
不正outputではcontinuation全体をrollbackします。

## Expression解析

`ParserHost::parse_expression_in_parse`はdocumentのdynamic syntax registryをfreezeし、1つの
transactional WASM environmentで`skript-parser`を実行します。Expression subscriptionは
`parser.expression` capabilityを宣言し、`ParseStage` / `Expression` phase / `Transform` modeを
使用します。型付きpayloadにはvirtual source全体、remaining rangeとmapped span、expected Java
classとplural、合法split位置、literal/expression flag、time state、depth、一致した有限type literal候補、
蓄積leaf候補が含まれます。hostはSSGのtype metadataとaliasから有限literal indexを一度だけ作り、
現在の合法split位置に一致する候補だけをWASMへ渡すため、registry全体を毎回copyしません。

CoreLibraryとaddonはVariable、Literal、Function、Customのleaf候補を追加し、open parser protocolから
返された解析済みchild rootを所有できます。登録
Expressionと型付きの子Expressionが一致した後、hostはparse tag、子Expression、generic parsed capture、既知の返値候補、
適用可能なproperty情報と対応component axisを含む2段目のpayloadを送ります。
CoreLibraryまたはaddonは実効Java返値型と
Multiplicityを確定するか、候補をrejectできます。componentはsemantic handlerごとに安定したhandler IDを付け、
`registered-syntax-handlers`へ1つ以上のtargetを宣言します。targetは`definition`、`registration`、`parser-class`、
`class-suffix`、`super-class`、`dynamic-handler`のいずれかです。
生成した式・効果には `inputs` を単独で指定できます。提供元と完全修飾名で定義を特定し、
パターン番号と原文の組、指定があれば提供元の版を照合します。パターンを絞り込むため、
登録全体を指定する式の根には使えません。
組ごとに版を指定する場合は、専用の購読を持つ登録計画が必要です。
`parser-class`は`kind: Type`だけで使用でき、
SSGが出力した完全一致のparser classへ照合します。複数targetはORとして扱われるため、1つのhandlerで複数のstatic登録とdynamic
definitionを処理できます。hostはstatic targetを読み込み時に一度だけcatalogへ照合し、解決したdefinitionIdと
registrationIdを`HostProfile`でcomponentへ渡します。`dynamic-handler`はparse時にdynamic syntax definitionが宣言した
opaqueなhandler IDへ照合され、catalog lookupは行いません。このtargetでもcapture parserと名前付きcontext requirementを
提供できます。実行時のsemantic選択はJava class suffixへ依存しません。

handlerには`kind: Type`も指定できます。解決済みのDefinition、Registration、parser-class、class-suffix、
super-class bindingは、型単位の`Expression` phase呼び出しの対象になります。Snapshotの有限literalも、component
handlerを要求せず所有Typeを候補へ加えます。hostは要求返値型との互換性で候補を絞り、直接assign可能なTypeを
converter経由のTypeより先に置いた上で、各groupを`typeParseOrder`順に並べます。payloadの`active-type`は
対象SSG Typeのsource record、addon、parser class、parse order、`before`/`after`関係を示します。componentはType
targetへsubscribeし、自身が担当するactive registrationだけを処理します。Type parserが文字列を解釈し、その値を
Literalとして返す構造です。Typeごとに候補listは分離され、stateとeffectsはnative側での採用まで保留します。
別Typeが生成済みの候補は失われません。
runtimeやregistryの情報がないためTypeを確定できない場合、componentは理由と任意のprovider IDを持つ
構造化unresolved結果を返せます。parserを持つTypeに適用可能なproviderから応答がなければ、hostは
そのTypeのregistration IDを含む同形式のunresolved結果を生成します。担当parserが入力を拒否した場合は
`type-parser-outcome: no-match`、候補または明示的unresolvedを返した場合は`handled`を指定します。
対象外のhookは`NotApplicable`を返します。handler宣言の有無ではなく実際の応答で判別するため、
`registered-syntax-handlers`を使わない直接のType subscriptionにも同じ規則が適用されます。
複合Typeが内部で使用するEntityDataのsupplier値などを必要とする場合は、既存の
`expression.type-options.all` context requirementを指定できます。runtime登録Type patternはcatalog読込時に
一度だけparse・索引化されます。componentはType registration IDと入力を
`catalog-data.registered-type-pattern-match`へ渡し、最初に一致した登録のregistration/pattern index、
元code name、値class、表現対象class、tag、markだけを受け取ります。これにより、Type固有の意味付けを
component側に保ったまま、数百件のpatternをleaf hookごとに複製・再parseする処理を避けます。
Javaのparser自体を実行したり、`usage`から文法を推測したりする機能ではありません。
このparser経路へ入るのは、SSGで`hasParser: true`と記録されたType登録だけです。
runtime parserを持たないTypeを`usage`や表示名から推測して受理することはありません。

各leaf候補は`before-registered`または`after-registered`のtimingを宣言します。native parserはCoreLibrary固有の
parser IDを識別せず、このfieldだけで登録Expressionとの前後関係を決めます。third-party parserもVariableStringの
ような早期parserを再現でき、通常のType literalは登録Expressionの後に維持できます。

handlerは名前付きhost contextも要求できます。また、`pattern-indices`、完全一致する`pattern-sources`、
必須・禁止parse tag、集約ParseMarkでtargetを
さらに絞れます。各list内はOR、空でないpredicate group同士はANDです。これにより特定構文をhostへ
hard-codeせず、Javaの`init`内の分岐をaddonから表現できます。capture parser optionの
`context.event-classes`（`;`区切りのJava class）と`context.value.<key>`はnested host parserのcontextだけを
一時的に上書きし、候補の成功・失敗にかかわらず外側contextへ復元します。
`host.expression`では、`context.value-from-child.<key>`によってそれ以前の型付きExpression captureから
`0.return-type`、`0.possible-return-types`、`0.multiplicity`、`0.metadata.<key>`のようなselectorで
context値を導出できます。`host.expression`は`parse.mode`（`all`、`expressions-only`、`literals-only`）、
`expression.expected-types`、`expression.time-state`にも対応します。capture indexはpattern内の
すべてのcaptureを出現順に数えるため、`<.+>`より前の`%type%` captureもindexへ含まれます。
`expression.type-options.all`は`ExprParse`のような構文へSSGの全Type optionを渡します。host側はJava class名を
知る必要がありません。各childにはnative node kindと任意のparser IDも含まれるため、componentはsource文字列を
推測せずliteral、variable、functionなどを区別できます。native parserは有効なcomponentが宣言した
場合だけ、通常は期待型と互換しないdynamic登録を候補へ含めます。これにより、未解決登録をすべての
型探索へ混ぜません。hostはnative
parserでstatic/dynamic登録Expressionと順位付けする前に、変更不可request field、UTF-8 range、
parser ID、return type/Multiplicity、metadataを検証します。nativeのrange、type、Multiplicity
検証後も各leaf dispatchのState/effectsは候補へ保留し、savepointへ戻します。同じ入力を複数Typeが
認識しても、採用されたExpression部分木の分だけを反映します。拒否、型不適合、非採用候補の
書き込みや診断は残しません。同じ処理は枝ごとに一度だけ適用し、backtrackingでは適用記録も
Stateと一緒に復元します。再帰matcher
呼び出しはそれぞれcandidate frameを持つため、子候補の選択が親のselected stateを上書きしません。
no-matchとparser failureでは開始時のStateStore savepointへ戻します。parse overlay revisionは
native memo keyに含まれ、candidate rollback時にはrevision自体も復元されます。

### Public semantic data

Expression semantic payloadの`public-data`（native Rustでは`public_data`）は、
owner-protectedな`metadata`とは別の公開dataです。各recordは一意な`schema-id`、
`1`以上の`schema-version`、およびJSON objectでなければならない`json` stringを
持ちます。hostが検証するのはこのenvelopeだけで、object内部のaddon固有fieldは検証
しません。schemaを定義したaddonがその意味を解釈します。特にhostはVariableDataの
semantic consistencyを検証しません。editorまたはaddonはname template、そこからの
`childIndex`参照、nodeのreturn typeとmultiplicityを整合させる必要があります。
list shapeを変更する場合は標準のmultiplicity fieldも変更してください。hostがJSONから
multiplicityを推測することはありません。

public dataはnode-localです。listは元になったExpression node自身に属し、schema内の
`childIndex`はそのnode自身の`children`を参照します。外側のEffect capture listや
`Grouped` wrapperのchild listを参照するものではありません。nativeのGrouped wrapperは
`public_data`を空のままにし、元のchildがrecordを保持します。reportとCLI outputも
nodeごとのlistだけを表示し、node identityをまたいでflattenしません。variable nameの
textはescaped `%%`を含むsource spellingを保持し、評価済みruntime keyではありません。
このsource-name dataを変更することはsemantic interpretationの変更ですが、元のsource
textを書き換えません。

`observe` hookはrecordを読めます。現在のcandidateに対して実行を許可された任意の
`Transform`または`Override` hookはrecordを置換・削除できます。caller orderが
適用されるため、後続hookは先行hookが採用したreplacementを見ます。schema IDはpublic
contractでありowner markerではありません。public dataはparse時のsemantic情報であり、
runtime variable valueでもshared `StateStore`のentryでもありません。variable typeの
trackingとserver側のvariable value mutationは実装されていません。変更してもinput
sourceやspanは変わらず、sibling/parent/child nodeを遡及編集せず、whole ASTを一括編集
することもありません。

既存の`hooks::Guest::invoke`では、crateがすでに公開しているWIT fieldを使って
CoreLibraryのvariable leafをExpression payload内で変換できます。次の例はpublic dataと
leafのreturn type/multiplicityを同じhookで変更します。

```rust,ignore
use exports::nlaocs::skript_parser_addon::hooks;
use nlaocs::skript_parser_addon::types::{
    AddonError, DynamicMultiplicity, HookDecision, HookEffects, HookInvocation,
    HookOutput, HookPayload,
};

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum VariableScope {
    Local,
    Global,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum VariableNamePart {
    Text { text: String },
    Expression {
        #[serde(rename = "childIndex")]
        child_index: u32,
    },
}

#[derive(serde::Deserialize, serde::Serialize)]
struct VariableData {
    scope: VariableScope,
    name: Vec<VariableNamePart>,
}

impl hooks::Guest for MyAddon {
    fn invoke(input: HookInvocation) -> Result<HookOutput, AddonError> {
        let not_applicable = || HookOutput {
            decision: HookDecision::NotApplicable,
            replacement: None,
            effects: HookEffects {
                diagnostics: Vec::new(),
                context_updates: Vec::new(),
                parse_requests: Vec::new(),
                parse_results: Vec::new(),
            },
        };
        let HookPayload::Expression(mut payload) = input.payload else {
            return Ok(not_applicable());
        };
        let Some(candidate) = payload.candidates.iter_mut().find(|candidate| {
            candidate.public_data.iter().any(|record| {
                record.schema_id == "nlaocs.skript.variable" && record.schema_version == 1
            }) && candidate.multiplicity == Some(DynamicMultiplicity::Single)
        }) else {
            return Ok(not_applicable());
        };

        {
            let Some(record) = candidate.public_data.iter_mut().find(|record| {
                record.schema_id == "nlaocs.skript.variable" && record.schema_version == 1
            }) else {
                return Ok(not_applicable());
            };
            let Ok(mut data) = serde_json::from_str::<VariableData>(&record.json) else {
                return Ok(not_applicable());
            };
            for part in &mut data.name {
                if let VariableNamePart::Text { text } = part {
                    *text = text.replace("price", "money");
                }
            }
            let Ok(json) = serde_json::to_string(&data) else {
                return Ok(not_applicable());
            };
            record.json = json;
        }
        candidate.return_type = Some("java.lang.String".to_owned());
        candidate.multiplicity = Some(DynamicMultiplicity::Single);

        Ok(HookOutput {
            decision: HookDecision::ContinueProcessing,
            replacement: Some(HookPayload::Expression(payload)),
            effects: HookEffects {
                diagnostics: Vec::new(),
                context_updates: Vec::new(),
                parse_requests: Vec::new(),
                parse_results: Vec::new(),
            },
        })
    }
}
```

この例は`Expression` leaf candidateを対象にしています。leafが持つ可変な型fieldは
`return_type`と`multiplicity`です。`possible_return_types`はleaf candidateのfieldではなく、
後段のregistered-Expression semantic payloadに属します。

CoreLibraryが提供するvariable schemaは`nlaocs.skript.variable` version `1`です。
JSON shapeは次のとおりです。

```json
{"scope":"local","name":[{"kind":"text","text":"money"},{"kind":"expression","childIndex":0}]}
```

`scope`は`local`または`global`です。`name`はsource-name templateであり、
expression partは同じsemantic nodeの既存childを指します。childのreturn typeや
multiplicityを重複して格納しません。

## Effect解析

`ParserHost::parse_effect_in_parse`はlosslessな`RawNodeKind::Simple` nodeを受け取り、indentationと
行末commentを除いた正確な`code_span`を照合します。完全なnative Function statementはEffectSectionと
Effect登録より先に共通の引数／signature resolverで解決し、既存のFunction／FunctionCall AST形状を
維持します。void呼び出しは値Expressionとしては引き続き不正で、statement結果をadditional-parseの
Expression adoption rootsへ追加しません。`host.effect`追加requestとrouted captureも同じnative Effect
入口を使います。static SSG Effectとfrozen dynamic登録は同じresolved orderを使います。`%type%` captureは
再帰Expression sessionへ入り直すため、採用Effectと子Expressionのstateは1つのtransaction階層で管理されます。

Effect subscriptionは`parser.effect` capabilityと`Effect` phaseを使います。hostはnative照合前に
category-levelの`SyntaxKind::Effect` hookを呼びます。exact pattern/registrationのsemantic hookは候補照合中に
実行され、外側のafter dispatchはunknownまたはnear-matchのdiagnostic用です。Skript互換の照合では、catalogの
`EffectSection` registrationを通常のEffectより先に試します。通常のEffectを採用した場合は`Effect` syntax-kind
targetを使いますが、one-line EffectSectionを採用した場合は`Section` syntax-kind targetを保ったまま`Effect`
phaseを使います。WITの`effect-candidate`は安定したidentityとcaptureを公開し、`effect-section` identityは
追加WIT flagではなく、host側dispatch targetの`Section` kindとcatalog lookupで保持されます。WITのpattern reference
自体はdefinition/registration identityとpattern indexを持ちます。typed payloadはdefinition/registration ID、element
class、pattern index、capture span、parse tag、XOR mark、解析済みConditionまたはnested Effect capture、dynamic
handler metadata、alternative、最遠failureを保持します。置換できるのは採用候補のhandlerとmetadataだけで、
registration identity、capture、alternative、spanはhostが固定します。

unknown、Reject、不正output、host failureではEffect入口のStateStore savepointへ戻します。
unknown nodeは正確なsource、mapped span、最遠failureを保持します。Reject hookのstateは破棄
されますが、そのdiagnosticは結果に残ります。

## ConditionとSection解析

Condition captureは登録pattern内の静的な`capture-index`を保持します。省略されたregex分岐があると、
この番号は連続しない場合があります。`condition-candidate.expression-bindings`は、この番号を
`children[expression-index]`へ明示的に結び付けます。hostは番号や対応関係の変更を拒否します。
native parserが解決時に記録した同じ対応を、最終ASTとborrowed capture viewも使います。
対応の欠落・重複・範囲外を、Expressionの並び順から推測して補うことはありません。

`ParserHost::parse_condition_in_parse`は、完全な外側の括弧を繰り返し外す挙動を含め、Skriptの
registration順でConditionを照合します。再帰Expression sessionを共有するため、Condition patternは
型付きExpressionを含められ、登録Expression、Effect、Sectionの意味付きregex captureとしても
再利用できます。

`ParserHost::parse_section_in_parse`はlosslessな`RawNodeKind::Section`を受け取ります。headerは通常の
Section、EffectSection、SectionExpression、frozen dynamic Sectionをまとめて照合し、採用候補には
3種類のmetadata flagを保持します。子SectionとEffectを再帰解析する前後で、hostは`parser.section`を使い、
`Section` phaseのexact registrationをdispatchします。block-formのEffectSectionはこのSection lifecycleを使います。
一方、one-lineの`RawNodeKind::Simple` EffectSectionは上記のEffect pathを使い、`Section` syntax kindを保ったまま
`Effect` phaseで処理されます。enter phaseのcontext updateはそのSection bodyと子孫だけへ適用されます。
未取得または複数取得されたbody nodeも、diagnostic付きpartial treeとして保持します。

各parse-contextには、外側から内側の順にread-onlyな`section-stack`を含めます。frameはparser所有の
scope/parent ID、完全なsyntax/addon identity、実装class、Section flag、capture、metadataを公開します。
このstackを変更したreplacement payloadはhostがrejectします。addon固有データには通常のcontext valueや
StateStoreを利用できますが、native control-flowの親子関係を偽装することはできません。

CoreLibraryはSkript標準のconditional、filter、loop、while、error-catching Section、`ExprWhether`、`ExprTernary`、
`EffChange`、`EffDoIf`、`EffSecShoot`、`EffSecSpawn`などのsemantic handlerを宣言します。addonも同じmanifest
宣言を使い、独自のraw、Condition、nested Effect captureを処理できます。

### Dynamic Structure登録

`dynamic-syntax-registry`では、static SSG Structureと同じparser向けmetadataを持つStructureを登録できます。
`structure-node-type`は`simple`、`section`、`both`から選び、`structure-body-mode`は`none`、`raw`、
`entries`、`trigger`から選びます。`entry-validator`には完全な宣言型`EntryData` treeを指定します。

これらのfieldはStructure専用です。別のsyntax kindで設定するとhostが登録を拒否します。`Simple` Structureは
`none`だけを使え、`entries` bodyにはvalidatorが必須で、validatorは`entries`との組み合わせでだけ使えます。
optional fieldを省略した場合は既存のdynamic登録との互換性を保ち、node typeは`both`、body modeはvalidatorの
有無に応じて`raw`または`entries`になります。

Component Modelではrecursive recordを直接表現できないため、validatorはflatな`entry-data` listとして渡します。
root entryの`parent-entry-index`は省略し、nested entryは親containerの0始まりindexを指定します。
`nested-validator-present`により、空のnested validatorとvalidatorなしを区別します。hostはindex、cycle、到達不能な
entry、重複key、fieldの組み合わせを登録前に検証します。

`default-value`は文字列化した簡易値ではなく、元のJSON documentです。JSONの`null`、array、object、number、
boolean、stringを失わずに渡せます。ABI層は値を解釈せず、native parserがlosslessな`serde_json::Value`へ変換します。
これによりStructure固有のdefault値をparserへ渡しつつ、WITはformat-neutralに保てます。

dynamic Structure candidateはheader照合前に宣言node typeでfilterされます。その後、宣言body modeとvalidatorが
通常のbody parserで使われるため、dynamic登録でもstatic Structureと同じcandidate/EntryValidator経路になります。

## Structure解析

`ParserHost::parse_structures_in_parse`はtop-level RawTree rootを二段階で解析します。native Rustは
Structure順序、`NodeType`、宣言的`EntryValidator`、body走査、transaction境界を担当します。
WIT `structure-payload`は安定したdefinition/registration ID、capture、解析済みentry、
Structure scoped context、候補をrootとするread-only subtreeを公開します。不変fieldは各hookの
直後に検証されるため、改変されたpayloadが次のaddonへ渡ることはありません。

`parser.structure` capabilityはexact registration hookを`enter-body`と`exit-body`でdispatchします。
enter hookは候補のreject、body context更新、`none`/`raw`/`entries`/`trigger`の選択、所有者付き
metadata追加を行えます。context updateはhook順で合成され、次のaddonから参照できます。
CoreLibraryの`StructEvent`、`StructFunction`、`StructCommand`も同じ公開ABIだけで実装されており、
addon固有Structureのためにnative parserを変更する必要はありません。

## Text macro

Text macroは`Preprocess` phaseの`ParseStage`へ`Transform` modeでsubscribeします。一致した
subscriptionは決定的なpriority順で実行され、その時点のvirtual UTF-8 sourceを受け取ります。

各outputはbyte rangeのeditを返します。hostはeditをsortし、overlap、不正なUTF-8 boundary、
曖昧な同位置insert、不正なanchorを拒否してから、output全体をatomicに適用します。置換textは
既定で置換対象のcall-siteへ対応し、任意の`anchor`を指定すると生成textを明示的なzero-width
位置へ対応付けます。複数macroのoutputではSourceMapを順次合成し、親子関係を持つText
expansionをExpansionGraphへ追加します。複数editのoutputや、過去の複数mappingをまたぐ置換は
全originを保持し、最初のcall-site以外を捨てずにexpansion DAGを構築します。

effects、Reject、addon errorのdiagnosticとparse requestのspanは、そのmacroへ入力された
virtual sourceに対するrangeとして解釈します。hostはguestが指定したoriginsを信用せず、
primary spanとrelated spanの両方を現在のMappedSourceから再構築します。これにより、後段
macroのeffectもそれ以前のすべての展開を辿ってoriginal documentへ対応します。不正な
diagnosticまたはparse requestのbyte rangeは、そのcallの不正出力として扱い、textとstate
変更をrollbackします。

pipeline全体をRejectした場合は、すべてのcallを未採用へ変更し、callのexpansion IDと、
復元後source graphに存在しないdiagnosticのexpansion参照を削除します。context updateと
parse requestも、Rejectされた変換と一緒に破棄します。Reject diagnosticの
`virtual-range`はRejectしたmacroの入力snapshotを指し続け、再構築したoriginがoriginal
document上の位置を示します。editor diagnosticにはoriginを使用してください。これにより、
返却metadataがrollback済みexpansionを参照することはありません。

各callにはStateStore invocation transactionがあります。addon error、trap、不正edit、
pipelineのRejectでは、対応するtextとstate変更を破棄します。成功したcallはread/write setを
公開し、将来のincremental parseがstate dependencyを追跡できるようにします。

`HostConfig`はexpansion数、生成replacement byte数、virtual source全体のbyte数を制限します。
pipeline全体のquotaを超えた場合は、元sourceとStateStore savepointへ戻します。

## Tree macro

Tree macroは`Tree` phaseの`ParseStage`へ`Transform` modeでsubscribeします。hostはlossless
RawTreeをpre-orderで走査します。各callには、その時点のtree全体、対象node ID、生成nodeの
depthを渡します。raw line、trivia、invalid reason、diagnostic、indentation metadata、
span、syntax contextもWIT payloadに含まれます。

`TreeEdit`の対象は現在のnodeです。対象nodeを0個、1個、複数の生成nodeへ置換する、Sectionの
bodyだけを置換する、元Sectionの子を生成Sectionの子の前後へ保持する、という操作ができます。
生成fragmentはlocal IDを使い、hostがIDの一意性、到達可能性、cycle、node kind、text、
親子関係を検証します。最終的なRawNode ID、ExpansionId、call-site span、SyntaxContextIdは
hostだけが割り当てます。

生成rootと生成Sectionの子は同じTree macro stageへ再投入されます。構造上のnestingとmacroの
再投入は独立したquotaで制限し、`max_raw_tree_depth`の既定値は256、
`max_tree_macro_expansion_depth`の既定値は64です。総node数、hook call数、output byte数にも
別のpipeline quotaがあります。さらにmacro identity、入力origin、subtree内容を組み合わせ、
直接・間接cycleを検出します。cycle時は現在のnodeを保持し、component failureと
`tree-macro-cycle` diagnosticを返します。

各候補はStateStore invocation transaction内で実行します。TreeEdit検証とstate採用はatomic
です。addon error、trap、不正edit、cycleでは現在のnodeを保持し、その候補の書き込みを
rollbackします。型付きRejectまたはpipeline quota errorでは、元tree、source provenance、
parse StateStore savepointを復元します。成功したeditはExpansionGraphへTree entryを追加し、
再帰的に生成されたnodeから完全なcall-site backtraceを辿れます。edit採用後は有効なRawTree
全体をpreorderでmapped virtual source arenaの新しい領域へ投影します。各RawNodeはSectionの
header/bodyを含む整合した生成後の実範囲を指すため、後続のsyntax parserは生成後のtextを読み、
diagnosticはmacroのcall-siteへ戻せます。以前の投影はprovenance用に参照可能なまま残りますが、
有効なRawTree nodeとしては扱われません。

## Pattern matching hook

`ParserHost::match_patterns_in_parse`は他のparser stageと同じparse transaction上でnative
matcherを実行します。`MatchingPayload`は入力と任意pattern、definition/registration ID、
pattern index、nested element/branch path、pattern source range、local input range、editor向け
mapped span、scope、timing、status、failure reasonを公開します。

matching hookはdefinition、registration、pattern、element scopeのbefore/afterで実行されます。
handled overrideは`matched`または`failed`を返す必要があります。matched elementは検証済みprefixを
消費でき、definition、registration、patternの広域matchはtrim済み入力全体を消費する必要が
あります。hook replacementでidentityとprovenance fieldは変更できません。

各syntax候補は同じparse StateStore savepointから開始します。失敗候補と非採用alternativeの
書き込みはrollbackされ、採用候補のStateStore書き込みとHookEffectsだけがparse結果へ残ります。診断と
call traceもその候補に対応する内容を復元し、非採用alternativeの分は合算しません。候補が
選べなかった場合には、最終failure traceから拒否理由の診断を取り出して返します。
## Hook rule

subscriptionはtarget、phase、signed priority、modeを指定します。

- `observe`: payloadを読み取れますが、置き換えてはいけません。
- `transform`: 後続hookへ渡すreplacement payloadを返せます。
- `override`: targetの通常処理に代わって処理します。

targetはparse stage、parser ID、syntax kind、definitionId、registrationId、または正確な
`registrationId + patternIndex`を指定できます。宣言的selectorでは現在のpattern、mark、tag、解析済みcapture、
実効return type、Multiplicity、metadataをAND条件で絞れます。return-type selectorは`exact`、`assignable`、
`convertible`のrelationを使います。catalog relationが不明な場合は`NoMatch`ではなく内部的に`Unknown`として
扱われるため、WASMが呼ばれ、component自身が最終的な適用可否を判断できます。

`NotApplicable`は「このpayloadは対象外」です。そのhookのreplacement、effects、StateStore write、dynamic syntax変更を
破棄して次へ進みます。`ContinueProcessing`は変更を採用して続行し、`Handled`は採用してchainを停止し、`Reject`は
拒否したcallをrollbackしつつdiagnosticを返します。

manifestの`catalog-annotations`はdefinition、registration、exact patternへ所有者付きmetadataを付けます。hostは
selector評価前にannotationを適用します。後段hookは他componentのmetadataを読めますが変更・削除できず、hookが
新規作成したmetadataにはhostがそのcomponent IDを記録します。

所有者付きmetadataをnative ASTへ移すときは`component-id/key`で表し、WITへ戻すときに構造化されたownerを
復元します。そのためcomponent ID内の`/`はnamespace separatorとして予約されています。

hostはcomponent登録時に、mode固有の動作、payload variant、subscription、capabilityを
検証します。runtime limitとtrap処理はWasmtime hostの責務です。

subscriptionの順序は決定的です。

1. parser、exact pattern、registration、definition、syntax-kind、parse-stageのtarget specificity
2. signed subscription priority
3. component load順
4. component manifest内の宣言順

overrideがhandledを返すと、後続の一致するhookを停止します。addon errorはcomponent failure
として報告されます。trap、timeout、fuel枯渇、resource-limit違反が起きたcomponentは
無効化されます。

## SSG Catalog data

hostがSSG由来の`Catalog`を持つ場合、`parser.catalog-data`をadvertiseします。各hookは全JSONを
payloadへ複製せず、`catalog-data` importから保持されたsnapshot全体をread-onlyで参照できます。

- `source`はformat、schema version、generatorのsnapshot IDに加え、保持した全filenameとbyte列を覆う
  正確な`source-digest`を返します。未知のManifest fieldだけが変わった場合もdigestは変化します。
- `documents`は`Manifest.json`を含む全source fileをpage単位で列挙します。`read-document`は
  保持された原文をrange単位で読み、大きなfileも最後まで取得できます。
- `resolve-alias`はglobal Skript aliasを1件だけ正規化して返し、component内でregistry全体を
  転送、decodeする必要をなくします。
- `block-data-status`はserver固有のBukkit BlockData registryの収集状態を返し、`block-data`は
  namespaced ID完全一致の1件だけを返します。hostが`BlockData.json`を一度だけparseしてcacheするため、
  Type parser呼び出しごとにcomponentがregistry全体を転送、decodeすることはありません。
- `records-by-registration-id`と`records-by-definition-id`は一致する全top-level JSON objectを、
  document名とarray indexの参照としてpage単位で返します。`read-record`は各objectをrange単位で
  読みます。重複IDも意図的に保持し、どの候補を使うかはaddonが判断します。
- `class-known`、`is-class-assignable`、`hierarchy-distance`、`can-convert`はhostの正規化済みclass・converter indexを使い、
  非互換とsource data不足を区別できます。型関係queryは`compatible`、`incompatible`、`unknown`を返し、
  `class-known = false`はsnapshotに未収録という意味であり、runtime classpathからの不在は証明しません。
  class不足を確定的な非互換として返しません。継承距離はassignability確認後にSkriptと同じ
  concrete superclass chainで計算します。
- `declared-method-exists`は収録済みclassへ`Class.getDeclaredMethod`相当の検索を行います。
  schema 5のmethod metadataがあれば`Some(false)`まで確定でき、旧snapshotや未収録classは`None`で
  unresolvedを維持します。
- SSG schema 5は`Language.json`も保持します。schema 3と4のsnapshotには保持されたLanguage entryが
  ありません。`catalog-data::language-value`は正確なcase-sensitive key lookupを行い、missing keyまたは
  旧snapshotでは`none`を返します。`language-pattern-matches`は保持されたregexがあればそれを使い、なければ
  callerのfallbackを使います。入力全体にmatchするようanchorされ、regexのcompileはguest fuelの外で行われます。

未知fieldも生JSONから利用できます。索引されたrecordは正しいJSONですが、空白やobject key順序は保証しません。
各page/chunkは既定32 MiBの`HostConfig::max_catalog_response_bytes`で制限されますが、paginationと
range readによりsource全体へ到達できます。このviewは不変なSSG source snapshotであり、dynamic
syntaxとtransactional runtime情報はそれぞれ専用APIを使います。
信頼する構築経路は`ssg::load`です。手動構築した`CatalogSource`を埋め込むhostは、事前にbytesを検証する
責任を持ちます。`RuntimeProfile`とsource Catalogが両方ある場合、schema/snapshot identityが一致しなければ
hostの構築に失敗します。

候補のstable IDから、型付きhook payloadにないfieldを取得できます。

```rust,ignore
fn read_record(record: &types::CatalogRecordRef) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut offset = 0;
    while offset < record.byte_length {
        let chunk = catalog_data::read_record(
            &record.source_digest,
            &record.snapshot_id,
            &record.document,
            record.index,
            offset,
            u32::MAX,
        )?.expect("不変なCatalogのrecordは読み取り中に消えない");
        if chunk.offset != offset || chunk.total_length != record.byte_length {
            anyhow::bail!("読み取り中にCatalog recordが変化した");
        }
        if chunk.bytes.is_empty() {
            anyhow::bail!("Catalog recordの読み取りが進まなかった");
        }
        bytes.extend_from_slice(&chunk.bytes);
        offset = offset.checked_add(chunk.bytes.len() as u64)
            .ok_or_else(|| anyhow::anyhow!("Catalog record offsetがoverflowした"))?;
    }
    anyhow::ensure!(offset == record.byte_length, "Catalog recordがdescriptorを超えた");
    Ok(bytes)
}

let mut offset = 0;
loop {
    let page = catalog_data::records_by_registration_id(
        &candidate.registration_id,
        offset,
        64,
    )?;
    for record in &page.items {
        if record.document != "Expressions.json" {
            continue;
        }
        let expression: serde_json::Value = serde_json::from_slice(&read_record(record)?)?;
        let accepted = &expression["acceptedChangers"];
        // addon/versionも調べます。IDは検索keyであり、一意なrow keyではありません。
    }
    let Some(next) = page.next_offset else { break };
    offset = next;
}
```

`catalog-record-ref`は正確な`source-digest`とgeneratorの`snapshot-id`の両方へ結び付いています。
保持byte列が異なるhostへ渡すと、偶然同じdocument/indexを読むのではなく拒否されます。

Expression source recordでchanger型の末尾に付く`[]`はJava配列classではなく、そのelement classの
複数値をchangerへ渡せることを表します。例えば`java.lang.String[]`は「複数の
`java.lang.String`を受け付ける」という意味です。`acceptedChangersState`も必ず確認してください。
`unresolved`の場合、SSGがcontractを確定できなかっただけなので、modeの欠如を「非対応」と断定できません。

Typeとliteral optionは正確な`Types.json` source recordを持ち、構造化supplier literalはnested literal indexも
持ちます。登録Expressionの子要素にはstableなdefinition/registration IDとpattern indexが含まれ、metadataには
`target-type`などのopenなsemantic roleも載せられます。Property optionには正確なsource recordとpayload上のindex、
一致理由、type code/element class、Property登録ID、Propertyのowner/handler、related typeのhandler/provider、
`acceptedChangers`、解決状態、`requiresSourceExpressionChange`も含まれます。同じ入力Java classでも、
異なる登録やhandlerは潰しません。これによりsemantic addonはJava class suffixやpattern indexを
ハードコードせず、Skript runtimeの検査を再現できます。複数登録が一致した場合、先行hookは
`selected-property-option-indices`へ採用候補を書き、hostのindex検証後にCoreLibraryが選択候補だけを評価します。
その他のSSG fieldも生source APIから取得できます。

Addonは解析済みExpressionの有効なchanger contractを、keyが`change-contract`のowned metadataとして公開できます。
値はschema versionと、所有するExpressionのregistration/parser identityへ結び付いたenvelopeです。

```json
{"schemaVersion":1,"subjectId":"expression:addon:registration","contract":{"state":"resolved","modes":{"SET":[{"className":"java.lang.String","multiple":false}]}}}
{"schemaVersion":1,"subjectId":"expression:addon:registration","contract":{"state":"unresolved"}}
```

CoreLibraryもProperty ExpressionとEffChangeの連携に同じcontractを使います。独自Expressionを提供するAddonも
このcontractを公開できます。複数providerが矛盾するcontractを公開した場合は、黙って1つを選ばずunknownとして扱います。
schemaまたはsubject identityが異なるcontractは、別Expressionへ誤適用せず拒否します。

## StateStore

StateStoreはhookとmacro呼び出しから使えるhost importです。

| Scope | Lifetime |
| --- | --- |
| `invocation` | 1回のcomponent call |
| `parse` | 1回のparse transaction |
| `document` | commitされたdocument revision |
| `project` | 1 project内のdocumentとaddon |
| `persistent-project` | LSP再起動後も保持するproject state |

namespaceは1 component専用にするか、明示的なschema declarationによって共有します。
shared declarationはschema ID、schema version、reader、writerを指定します。valueはraw、
CBOR、JSON encodingのいずれかを宣言しますが、hostはbytesの内容を解釈しません。

component callごとにinvocation overlayを作成します。reject、trap、不正なcallではrollback
します。採用されたcallだけをparse overlayへmergeします。document revisionが最新で、
project revision conflictがない場合に限りparseをcommitします。persistent project stateは
OSのapplication data directory配下の`redb`へ保存し、canonical project URIごとに分離します。

## Dynamic syntax

`HostConfig::syntax_catalog`にSSG由来の`Arc<syntaxes::Catalog>`が設定されていると、
hostは`parser.dynamic-syntax`をadvertiseします。componentは次の操作を行えます。

- component/local IDでnamespace化された新規syntaxの登録
- definition IDまたはregistration IDによるstatic syntaxのoverride
- staticまたはdynamic syntaxに対する順序制約の追加
- 自身が登録したdynamic entryの削除

更新できるのはcomponent初期化中とDocument/Preprocess prepass中です。後続のparser phase
より前にregistryをfreezeします。immutable snapshotはstatic候補とdynamic候補を決定的な
topological orderで結合します。rejectやhost failureでは、StateStoreと同時にdynamic更新も
rollbackします。componentをunloadすると将来のsnapshotからentryが消えますが、すでに
freezeされたdocument snapshotは変更しません。

Catalog未接続時は、このcapabilityを意図的に利用できません。

## AST macroとhygiene

nativeなStructure parseの後、hostは採用されたsyntaxをdata-onlyな`AstTree`へ射影し、
nodeを決定的なpreorderで巡回します。AST macroはparse stage、syntax kind、definition、
registration、patternを対象にできます。replacementのrootが0個ならlist要素を削除し、1個なら
置換し、複数ならlist位置へspliceします。単一nodeを所有するcaptureには1 rootだけを返せます。

node ID、graph参照、source span、syntax参照、metadata namespaceはhostが所有します。addonの
fragmentは採用前にすべて検証し、canonicalizeします。生成nodeには新しい展開固有の
`SyntaxContextId`を割り当て、call-site指定なら置換対象のcontextを継承します。definition-site
指定は解決方針として保持し、展開のcomponentとhookが定義元addonを識別します。`preserved`は
対象subtreeにある同一identityのnodeだけに許可します。採用した置換はText/Tree macroと同じ
provenance graphへAST expansionとして登録します。

不正fragment、addon error、trapはそのinvocationだけをrollbackし、元nodeを維持します。
typed rejectionまたはfatalなhost quotaではAST stage全体をrollbackします。再帰深度、tree深度、
call数、node数、output sizeは`HostConfig`で制限します。AST stageより前のsyntax parseが書いた
stateは、後続macroが射影nodeを削除しただけでは戻しません。document cancel時はparse transaction
全体をrollbackします。

## Native host API

主なentry pointは次のとおりです。

- `ParserHost::new`: 必須CoreLibraryをinstantiateする
- `parse_document`: Text macro、RawTree、Tree macro、二段階Structure parse、AST macroを
  1つのatomicなdocument revisionとして実行する
- `load_addon` / `unload_addon`: component lifecycleを管理する
- `begin_parse`: multi-phase parse transactionを作る
- `dispatch_in_parse`: 一致するhook subscriptionを呼ぶ
- `expand_text_in_parse`: 既存parse transaction内でText macroを実行する
- `expand_text`: 1 pipeline分のparse transactionを作るconvenience API
- `expand_tree_in_parse`: 既存parse transaction内でTree macroを再帰実行する
- `expand_tree`: 1 tree pipeline分のparse transactionを作るconvenience API
- `expand_ast_in_parse`: 既存parse transaction内でhygienicなAST macroを実行する
- `expand_ast`: 1 AST pipeline分のparse transactionを作るconvenience API
- `dynamic_syntax_snapshot`: 候補をfreezeし、順位付きsnapshotを取得する
- `match_patterns_in_parse`: transactional WASM hook付きで順位済み候補を照合する
- `parse_expression_in_parse`: 型付き再帰Expressionを解析する
- `parse_condition_in_parse`: registration順でConditionを解析する
- `parse_effect_in_parse`: simple RawTree nodeをEffectとして解析する
- `parse_section_in_parse`: Sectionとそのbodyを再帰解析する
- `parse_structures_in_parse`: top-level Structureと選択されたbodyを解析する
- `dispatch`: 1回のdispatch transaction用convenience API

editorやserverからは通常`parse_document`を使用します。SSG runtime profileからversion依存の
RawTree動作を選び、未知の構文を回復用`StructureDocument`として保持し、全pipeline完走後だけ
採用済みStateStore writeをcommitします。cancelまたはfatal failure時にはdocument scopeの
dynamic syntaxも一緒にrollbackします。`DocumentParseResult::ast`がmacro適用後の正規data treeで、
採用syntaxのsummary、metadata、schema-version付きpublic dataを保持しますが、addon固有schemaの
中身は解釈しません。`DocumentParseResult::syntax`はnativeな回復traceとして残り、AST macroでは
書き換えません。将来のRust semantic databaseはこの中立なASTを入力にでき、StateStoreは正規の
LSP symbol databaseではなくaddon state/cacheのままです。

cancelはphase境界で協調的に確認します。長いnative parse中にcancelされた場合も、そのphaseが
戻り次第commitを止めます。

`HostConfig`はcall fuel、epoch timeout、Wasmtimeのmemory/table/instance limit、dispatch
output quota、Text/Tree/AST macro quota、StateStore設定、任意のsyntax Catalogを管理します。

## Source構成

| Path | 役割 |
| --- | --- |
| `../skript-addon-sdk/wit/` | Component Model package、world、record、variant、host import |
| `src/bindings.rs` | WITから生成されるWasmtime binding |
| `src/host.rs` | component lifecycle、subscription、dispatch、limit、dynamic syntax bridge |
| `src/host/document.rs` | atomicな単一document pipeline、cancel、正規AST結果 |
| `src/host/ast_tree.rs` | native回復syntaxからdata-only ASTへの射影 |
| `src/host/ast_macro.rs` | AST subscription dispatch、検証、hygiene、provenance、置換 |
| `src/state/mod.rs` | namespace registryとin-memory transactional StateStore |
| `src/state/persistent.rs` | `redb` persistent-project backend |
| `tests/contract.rs` | host/guest binding contract |
| `tests/host.rs` | CoreLibrary lifecycleとWasmtime動作 |
| `tests/state.rs` | scope、permission、conflict、quota、persistence |
| `tests/dynamic_syntax.rs` | SSG fixtureに対する実WASM dynamic registration |
| `tests/text_macro.rs` | 順序付き実WASM展開、diagnostic mapping、rollback、quota、trap |
| `tests/tree_macro.rs` | 実WASM node/body edit、再帰provenance、cycle、rollback、quota、trap |
| `tests/ast_macro.rs` | 実WASM 0/1/N置換、hygiene、provenance、rollback、cycle、quota |
| `tests/document.rs` | modern/legacyのend-to-end parse、Tree生成syntax/diagnostic、回復、cancel、stale revision |
| `tests/pattern_match.rs` | 実WASM element overrideと採用候補だけを残すStateStore rollback |
| `tests/structure.rs` | 実CoreLibrary Structure lifecycle、Event capture、EntryValidator、未知addon entry |

## テスト

integration testより先に埋め込みcomponentをbuildします。

```sh
cargo run -p xtask --locked -- build-core-library
cargo run -p xtask --locked -- build-test-components
cargo test -p parser-wasm --locked
```

workspace全体のcheckでは、host専用dependencyがguest componentへ誤って必要になっていない
ことも確認します。
`1`以上の`schema-version`、およびJSON objectでなければならない`json` stringを
持ちます。hostが検証するのはこのenvelopeだけで、object内部のaddon固有fieldは検証
しません。schemaを定義したaddonがその意味を解釈します。

### ソースを保持するコード編集と表示範囲

WIT 0.44.0 / ABI 26.0 では汎用の EditCode Tree 操作を追加した。現在のネイティブノードの種類・子・syntax context を保持し、未変更のソース区間と置換部分の出所を分離する。オフセットは物理ソースとバイト単位で一致する decoded code に対する値で、anchor・空または重複する範囲・改行・字句変換で対応が曖昧な範囲は拒否する。変更のない編集は展開を作らない。後続providerは編集済みsnapshotを参照し、同じproviderを再実行しない。ReplaceNode の生成文脈と再入動作は維持する。

構造一覧には、元文書全体に結び付いたネイティブの元範囲を使用する。ヘッダーと選択範囲の完全なソース一致・provider証明・現在の所有者の一意性を検証し、本文の展開だけで元のヘッダーを失わないようにする。この表示範囲をソース編集や本文の型保証には使用しない。

### Private State の semantic receipt の範囲

所有 component の Private Invocation/Parse namespace への採用済み書込みは、
host receipt・発行者・State 依存を保持します。その直接の到達範囲は局所的なので、
この書込みだけを文書全体の semantic writer にしません。private の所有者は実際の
host caller から解決し、他 component へのアクセス権を設定できません。共有・長寿命
scope・所有者不明の書込みや、State API の捕捉済みエラーと成功書込みが混在する場合は、
保守的な文書全体の依存として扱います。context・追加解析・動的登録の作用も従来どおりです。

局所作用は純粋性・型・incremental 再利用の証明ではありません。実際の node 変換、
祖先と部分木の writer、未接続の採用済み receipt、型の発行者の一意性、native の
source/revision 検証を維持します。表示用の所有権は型の権限を与えません。
現在の WIT 0.50 / ABI 32 の StateStore 契約（layoutは0.47 / 29から不変）で host が区別するため、addon の新しい
宣言や opt-in は不要です。

採用された Structure Exit は、検証済み metadata を最終候補へ返します。Rust の
`StructureExitDecision::Accept` は metadata を持ち、無変更の環境も入力 metadata を
引き継ぎます。拒否・取消では採用せず、Exit receipt の未接続を偽の文書全体依存にしません。

## 入力を認証した値の根拠

`parser.semantic-value-facts` v1 は、現在の式入力をホストが認証し、親の選択した根拠だけを合成する任意機能です。式が公開する型、値の候補・欠落可能性、保存後の保証、評価時の作用を区別し、ノード全体の単一提供元チェックは維持します。ABI 31のmetadata（layoutはABI 29から不変）を使い、この機能を必須とするaddonは未対応の古いhostで拒否されます。[契約・上限・制限](../docs/wasm-value-facts.md)を参照してください。


See [direct entry scope plans v1](docs/structure-entry-plans.md) for the optional
`parser.structure-entry-plans` capability, ownership, lifetime and bounded context contract.
