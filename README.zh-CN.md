# Robot Failure Lens

[在线演示](https://robot.gravioncloud.com/) · [English](README.md) · [部署与运维](SERVICE.md) · [MPL-2.0](LICENSE)

Robot Failure Lens 用于检查 LeRobot v3.0 抓放实验，追溯启动、动作和视频，复核失败并比较 A/B 结果。Rust 负责校验、判定与统计，TypeScript 提供中文交互界面。工具不控制机器人。

下图来自默认合成演示，不代表真实设备的性能。

![实验概览](docs/images/overview.png)

![失败复核](docs/images/review.png)

![A/B 实验对比](docs/images/compare.png)

## 快速开始

只看演示可直接访问上方链接。要断网使用，请按[中文离线报告](#中文离线报告)构建四个文件，双击 index.html。需持久化任务与快照时按[部署说明](SERVICE.md)选择回环目录模式或 HTTPS 同源上传模式。服务安装命令、口令初始化与轮换、旧版直达入口和 API 路径均见该文档。

## 定位命令

给定数据集目录和 episode 编号，输出各相机的 MP4 区间与对应动作行。

```sh
export CARGO_TARGET_DIR=/absolute/path/outside-the-repository
cargo build --locked
"$CARGO_TARGET_DIR/debug/robot-failure-lens" locate /absolute/path/to/dataset 1
```

构建需要 Rust 和 Cargo。编译后的命令直接读取本地 JSON、Parquet 和 MP4，无需 Python、FFmpeg 或网络。成功输出 `schema_version: 1` 的 JSON。找不到记录或无法确认范围时，标准错误给出原因和相关文件或字段，退出码非零，标准输出为空。

## 输出字段

| 字段 | 含义 |
| --- | --- |
| `dataset`、`episode_index`、`episode_metadata` | 数据集绝对路径、episode 编号，以及元数据分片和零基行号 |
| `actions.file_rows`、`actions.dataset_indices` | 该 Parquet 文件内的物理行区间及数据集全局 `index` 区间 |
| `actions.timestamp_seconds`、`actions.observed_last_timestamp_seconds` | 段内动作时间。起点和末行取自 Parquet，排除的右端点由行数除以帧率推算 |
| `cameras[].nominal_seconds` | 原始 episode Parquet 视频偏移，保留浮点尾差 |
| `cameras[].verified_container_samples`、`verified_container_seconds` | 用 MP4 容器样本表确认的零基样本区间及时间。用整数样本号做边界判断 |
| `cameras[].container_ticks_per_second`、`container_ticks_per_sample` | 容器视频时基。样本号乘每样本 tick 数，再除每秒 tick 数可得到秒数 |

除 `dataset` 外，文件路径均相对于数据集根目录。所有区间采用 `[start, end_exclusive)`。

## 支持范围

- 支持完整、已落盘且读取期间保持不变的 LeRobot v3.0 数据集。使用标准 `meta/info.json`、`meta/episodes/chunk-NNN/file-NNN.parquet`、`data/chunk-NNN/file-NNN.parquet` 和 `videos/相机键/chunk-NNN/file-NNN.mp4`，不接受自定义模板。数据集内部路径拒绝符号链接，在 Unix 上也拒绝硬链接。相机键限 ASCII 字母、数字、点、下划线和连字符，并以字母或数字开头。
- 读取全部 episode 元数据，要求 ID 和全局索引从零连续覆盖声明的总量。检查目标动作分片中的每一行及目标 episode 所用的各 MP4，共用这些 MP4 的其他 episode 也参与区间检查。动作行要求 `episode_index`、`index`、`frame_index` 和局部 `timestamp` 一致，`action` 非空。暂未检查动作向量内部元素或语义。
- 以 1 至 1000 fps 的单一帧率校验所读取的动作时间和各相机的偏移，每条动作对齐一帧。MP4 需是单一启用视频轨、非分段、恒帧率、零起点、无组成时间偏移，允许不改变时间轴的单条编辑记录。检查样本时长、样本计数和样本字节区间。每个受检视频需从零开始被元数据完整覆盖，无缺口或重叠。
- MP4 的电影时长（`mvhd`）、视频轨时长（`tkhd`）和适用的编辑时长（`elst`）均须覆盖最后一个视频样本的完整显示区间。轨道与编辑时长可向上舍入，增加量须同时小于一个电影时钟刻度和一个视频样本时长。
- MP4 结果验证的是容器表中标明的样本边界及相应字节范围。编码帧是否能解码、实际画面及指令与机械动作的物理同步，需要独立验证。支持格式之外的输入会报错。

格式依据见 [LeRobot v3.0 文档](https://huggingface.co/docs/lerobot/lerobot-dataset-v3)，MP4 样本表通过 [mp4parse](https://docs.rs/mp4parse/0.17.0/mp4parse/) 读取。

## 许可证

项目自有源码采用 Mozilla Public License 2.0（`MPL-2.0`），见 [LICENSE](LICENSE)。第三方依赖及外部数据适用各自许可证。

## 批量质检与 A/B 统计

```sh
"$CARGO_TARGET_DIR/debug/robot-failure-lens" audit launches.json annotations.json datasets.json reviews.json > report.json
```

`launches.json` 和 `annotations.json` 使用 [启动与标注 JSON Schema v1](schemas/rb003-input-v1.schema.json)，仓内有[四次启动样例](tests/rb003/launch-complete.json)和[标注样例](tests/rb003/annotations.json)。一次命令处理一个批次和一份标注快照。JSON 必须使用 UTF-8。两份文件的 `batch_id` 必须匹配。启动计数应来自已核对的启动流水，只有采集文件时仍可报告已知启动，分母用 `null`。相同启动和相同标注会去重并报告信息级提示。

结构项须写成 JSON 对象，枚举项须写成 JSON 字符串，列表继续使用 JSON 数组。输入或复核的结构错误会报告文件及可定位的字段路径。启动身份可信时仍计入分母。无效的最新标注使该次判断保留为未知，无效的复核记录不能确认该次标注。

`datasets.json` 将每个 `locate.dataset_id` 映射到由操作者冻结的本地 LeRobot v3.0 数据目录。目录可为绝对路径，也可以相对于映射文件所在目录。工具核对当前数据的边界，操作者负责保持 ID 对应同一数据快照。

```json
{
  "schema_version": 1,
  "datasets": {
    "synthetic-grasp-v1": "./dataset"
  }
}
```

`reviews.json` 可选，用于导入操作者已经核对的可读范围、跨来源对齐情况和逐字段判断依据。未提供记录时，程序仍检查引用范围和报告启动数，无法证实的结果、介入与失败环节为 `unknown`。以下复核结构仅作样例，表示复核人确认 r01 的结局依据覆盖样本 [7, 10)。声明 `whole_run` 须确认实际录像或动作覆盖整次启动，并在区间内可读。复核文件需与实际数据和标注一致。

```json
{
  "schema_version": 1,
  "batch_id": "example-batch",
  "reviews": {
    "r01": {
      "source_ref": "review-record/r01",
      "locate": {
        "dataset_id": "synthetic-grasp-v1",
        "episode_index": 0,
        "locate_schema_version": 1
      },
      "revision": 1,
      "video": {
        "observation.overhead": {
          "coverage": "whole_run",
          "ranges": [{"start": 0, "end_exclusive": 10}]
        }
      },
      "actions": {
        "coverage": "whole_run",
        "ranges": [{"start": 0, "end_exclusive": 10}]
      },
      "alignment": "unknown",
      "judgements": {
        "result": {
          "judgement": {
            "value": "completed",
            "evidence": [{
              "source": "video_samples",
              "camera_key": "observation.overhead",
              "start": 7,
              "end_exclusive": 10
            }],
            "note": null
          },
          "requires_alignment": false
        }
      }
    }
  }
}
```

- 复核范围按各自来源的零基半开区间填写。视频使用 MP4 的样本号，动作使用 Parquet 文件内的物理行号。覆盖状态可为 `whole_run`、`partial`、`unavailable` 或 `unknown`。后两种的 `ranges` 为空。视频以相机键区分。
- `judgements` 中可分别复核 `result`、`intervention` 和 `failure_stage`。结论、引用及备注必须匹配选中的标注修订。`revision: null` 可用于只复核来源覆盖的记录。依赖跨来源对齐的判断须设置 `requires_alignment: true`，并有独立的 `alignment: "verified"` 依据。另两个对齐状态为 `unknown` 和 `misaligned`。确认无介入或确认无失败环节要求引用覆盖一个已复核的全程来源。
- 输出 `kind: "audit_report"` 和 `schema_version: 1`，包括逐次启动、原始标签、标注来源、复核后的判断及证据、分组计数、A/B 可比性和逐条问题。证据引用会列出文件、范围和时间来源。批次分母未知或为零时，自主完成比例为 `null`。分组条件冲突只影响可能接收该启动的组及未知组的分母，已确认的批次分母仍可保留。
- `audit` 成功写出报告即退出 0。资料错误及证据不足写入 `issues`，调用方应检查 `severity` 和 `code`。参数错误或报告写出失败退出非零。命令直接调用 `locate` 的 Rust 实现进行文件和区间核验。画面内容、操作者是否介入和设备时钟同步由独立复核给出。当前版本逐个运行定位，多个运行共享分片时会重复读取。

仓内集成测试通过实际命令验证合成统计样例。测试临时生成 LeRobot v3.0 的 Parquet 和容器样本表，并提供明确标注为合成的证据复核。无需仓外数据或媒体解码工具。

```sh
cargo test --workspace --locked
```

### A/B 对比和失败分布

打开报告的 `#compare` 页。每个批次按任务、起点和程序版本分开显示。Rust 检查两组启动分母已知且非零、归属明确、实验设置、相机设置与标定一致，并要求闭爪等待时间组内固定、组间不同。不可比较时列出原因，保留可确认的实际计数，不给出组间差值。差值按 B 减 A，以百分点表示，仅描述当前批次。

- 在 audit_report v1 中，新增可选的 `groups[].breakdown` v1。任务完成率使用所有完成次数（含有介入）除以该组总启动数，自主完成率仍只计算已确认无介入的完成。未知或零分母给出 null。旧报告缺少新字段时显示「未提供」，不从行记录推算。
- `run_ids` 关联分配到该组的运行，`failed_run_ids` 仅关联结果确认为 failed 的运行。`failure_stages` 逐项给出可见环节、次数和对应运行。已确认失败而环节证据不足时保留在未知桶。中断、缺录与介入本身不表示失败。环节描述不代表根因。`comparisons[].difference_b_minus_a` 仅在可比时返回 v1 差值对象。
- 点「筛查」看组内运行，点失败数或分布中的非零次数进入对应复核队列。分布条以本批次已确认失败总数为统一刻度，旁边显示次数。修改组别或结果筛选时解除环节限定，切换报告清除旧队列。

## 数据集与实验任务服务

可选的 [本地目录与服务器上传服务](SERVICE.md) 使用 Axum、SQLx 和 SQLite。默认公开合成演示，管理员从「管理数据集」登录后导入并核对文件与逐段质检问题。从数据集详情选择「用此数据集创建任务」，可保存草稿并绑定实际启动清单、人工标注和复核 JSON，执行 Rust 分析并下载报告。详见 [实验任务](SERVICE.md#实验任务)。服务与离线报告各自独立，原有 CLI 和离线入口无需启动服务。构建 Rust 包还需 C 编译工具链编译 SQLite。

### 历史快照与标注重算

管理员在本地或服务器模式下每次成功执行分析都会生成独立快照。打开「历史快照」，按批次筛选或检索任务、数据集和快照编号。详情保留原任务修订、当时条件、报告摘要和证据。任务或源数据发生变化时仍可读取旧结果，原件不随快照复制。

从同一快照下载完整报告和原标注，按下文的[人工标注与重算](#人工标注与重算)在离线页追加修订并导出。打开当前任务的最新结果，在「标注重算」选择完整标注和本次独立复核，点击「重算并保存新快照」。未提供匹配复核的判断为未知。新修订和快照在同一事务中提交，旧版本仍可下载。每库最多 256 个快照，达到上限会拒绝新增。离线 CLI 输出由操作者自行存档。

## 中文离线报告

报告页读取上面的 Rust `audit_report` v1 JSON。可以从批次汇总筛查运行，检查 A/B 是否可比较，并逐条展开证据、来源时间和问题。批次问题单列，分母未知和比例 0% 分开显示。

使用 Node.js 20 或以上构建。TypeScript 版本由 `package-lock.json` 固定。构建目录须为空，并位于代码仓外。

```sh
cd web/report
npm ci
npm run check
npm test
rb_report_dir="$(mktemp -d)"
npm run build -- "$rb_report_dir"
```

直接打开输出目录的 `index.html`。默认进入标有「演示数据」的合成抓放实验，默认批次有 100 次启动、85 次完成（其中 79 次自主完成）、11 次失败、4 次结果未知。右上角可切换到四次启动或启动总数未知的对照批次。演示快照来自公开的合成测试样例，由 Rust 集成测试逐项核对。演示场景与标注练习在浏览器内运行，不附原片。移动时把 `index.html`、`report.css`、`report.js` 和 `sample.js` 放在同一目录。使用时无需服务器、网络、Node.js 或 Python。

点击指标卡可筛查相应运行。也可在运行记录区组合检索编号（忽略大小写、部分匹配）、结果或问题、介入状态和组别。实验对比跳转保留任务、起点和版本限定，点击「清除筛查」解除。筛选仅改变列表，批次指标和趋势保持不变。列表按报告顺序每页 10 条，换页后优先选中该页第一条失败记录，若无失败则选中首条。点击编号展开并选中，再点「复核此运行」或上方的「进入复核」定位同一条记录。带有效定位的本地记录可从「载入本次回放」进入原片选择。切换运行时关闭不匹配的播放器。

### 失败复核

在「实验概览」拖动模拟帧滑块、点击播放，再点「进入复核」。也可直接打开 `index.html#review`。桌面左侧是复核队列，窄屏下队列位于播放器和标注工具下方。选中运行后可查看原始记录、文件范围、问题和复核依据。切换页面会暂停播放，同一运行从概览进入复核会保留模拟帧位置。

- **内置合成演示**提供机械臂示意、时间线和动作曲线。可点时间节点、拖动曲线或用方向键逐帧定位。完整示意为 8 秒，每秒 20 帧，含起止位置。结果未知时只演示接近阶段。高度和开度是归一化绘图前的示意值，模拟帧、事件与原报告的证据样本没有时间对应关系。场景不还原实际画面或人工操作。
- **人工标注练习**可选结果、介入和环节，填写备注并记录当前模拟帧。练习和未记录的修改按演示批次与运行隔离，仅本页保留，刷新清除。不生成证据、导出文件、更新原报告或改变统计。
- **本地或构建时选定的报告**只提供真实文件入口。证据定位区显示报告中的相机样本或动作行半开区间，只有可核对的引用允许跳转。编辑人工标注时，选择生成报告的原标注，修改后导出，再用下文 Rust 命令重算。切换队列时其他运行的草稿仍在本页，重新选择该运行并点「编辑人工标注」可继续。

「打开本地报告」可导入 Rust 生成的 `audit_report` v1，来源标为「本地报告」。本地文件仅在页面内读取。「返回演示」恢复上次查看的演示批次。切换来源时重置原片、回放数据和筛选。存在标注草稿时，页面只接受对应的本地重算报告，或由你确认放弃草稿后切换。损坏或不支持的报告会提示错误，无草稿时会清除旧视图。

构建时可在命令末尾添加 `--sample /absolute/path/to/report.json`。该文件首屏优先显示，来源标为「内置报告」，可通过「查看内置报告」恢复。文件完整内容将写入 `sample.js`，分享构建目录前请核对这份报告及其中的路径和数据。

纯静态模式下六个页面共用当前报告。实验概览和失败复核保留运行筛查、证据展开、回放和人工标注入口。实验对比展示 Rust 的分组与可比性结论。数据集和实验任务页只读展示本报告已有的引用和条件。历史报告页展示当前快照及输入来源，其他历史文件需手动打开。页面内切换可使用 `#overview`、`#datasets`、`#tasks`、`#review`、`#compare`、`#reports`。刷新会重新打开构建时的默认内容。

### 报告指标契约

任务完成率是全部完成次数除以启动总数，包含介入后完成。自主完成率是已确认无介入的完成次数除以启动总数，由 `batch.autonomous_completion_rate` 提供。人工介入与结果分别记录，介入未知不能认定为自主。中断或漏录仍计入启动总数。分母未知或为零时比例为 `null`，页面显示「未知」。已观测启动次数 `observed_start_count` 只代表观测下界。

Rust `audit` 在报告顶层输出 `overview` 对象。历史 v1 缺少扩展或扩展指标时显示「未提供」。扩展版本独立于报告版本，页面直接展示 Rust 提供的比例和区间。以下为扩展结构示例。

```json
{
  "schema_version": 1,
  "task_completion_rate": 0.5,
  "trend": [
    { "first_start": 1, "last_start": 4, "task_completion_rate": 0.5 }
  ]
}
```

首末启动序号从 1 开始，包含两端。每项比例均为 `0` 到 `1` 的数值或 `null`。趋势不可用时 `trend` 为 `null`，点值未知时保留对应区间及空值。Rust 只在启动分母已知且大于零、去重后的每次启动都具备有效且互异的 UTC `started_at` 时生成趋势。按时间升序每 20 次启动一组，尾组按实际次数计算，未知结果仍在分母中。时间缺失、无效或相同会使趋势不可用，不影响已确认分母的整批比例。趋势与列表的顺序可以不同。浏览器直接绘制区间值，未知点断开，不从清单顺序或现有计数推算比例和趋势。

需要核对演示快照时，从仓库根目录执行以下命令。测试从合成启动、人工标注与复核生成独立的 Parquet 和 MP4 样本表，通过真实命令核对三份报告。设置环境变量可另存一份仅含合成数据、去除本机路径和标注输入绑定的快照，目标须为新文件。

```sh
rb_demo_dir="$(mktemp -d)"
RFL_DEMO_OUTPUT="$rb_demo_dir/demos.json" cargo test --locked --test audit bundled_demos_match_synthetic_audit_output
```

### 视频和动作定位

对需要查看的每个 Episode 从生成 audit 报告时使用的同一份本地数据集导出回放数据。

```sh
"$CARGO_TARGET_DIR/debug/robot-failure-lens" replay /absolute/path/to/dataset 1 > episode-1.json
```

在离线报告中展开对应运行，选择「查看视频与动作」或证据下的「定位此片段」。打开相应的回放 JSON，再选择相机和原始 MP4。已校验的同一原片可以在相邻运行之间复用。可用滑块、上下一帧或点击曲线逐帧定位。「逐帧播放」逐个确认实际画面后再前进，到区间末帧停止，再按播放从该区间首帧开始。速度受解码和确认延迟影响，不代表原片实时速度。手动定位、切换运行或离开页面会暂停。证据范围的右端点不计入片段。

首次加载会等待浏览器实际呈现画面。若播放器报告错误，页面清除当前画面和动作。重新选择原片后，从当前整段或证据片段的首帧开始。

`replay` 复用 `locate` 校验。它导出 `replay_bundle` v1，含定位结果、动作物理行和全局索引、局部帧号、Parquet 原始时间戳和数值，以及各原片的字节大小和 SHA-256。支持有限浮点数和 JSON 安全整数的标量或一维向量。动作分量数须固定。缺失、非有限数值或不支持的结构会报告受影响的行并退出非零。

浏览器核对定位信息和原片内容后，使用浏览器报告的实际帧时间确认样本。确认之前可以看独立动作曲线，当前动作与对应标记保持隐藏。动作和视频按同一运行内的序号关联，物理时钟同步仍需独立验证。浏览器需支持视频编码、SHA-256 及逐帧回调。Web Crypto 会在校验时读取整份 MP4，大文件的内存占用随文件大小增长。

### 人工标注与重算

1. 用当前 Rust `audit` 生成报告。新版报告在 `inputs.identities` 记录启动清单、标注和数据集映射的字节大小与 SHA-256。旧版报告仍可打开查看。编辑需要用当前版本重算后的报告及生成它时使用的原标注文件。原标注重新排版后也需重新生成报告。
2. 展开运行，选择「编辑人工标注」及「打开原标注 JSON」。填标注人，分别修改任务结果、人工介入和失败环节。先核对视频或动作，再引用该运行内已定位的视频样本或动作物理行。起点包含在内，终点排除。证据不足时选择「未知」。浏览器检查引用范围，证据的可读性和对判断的支持由独立复核记录确认。
3. 选择「导出标注 JSON」。导出的 `annotations` v1 保留旧记录，给每个有实际更改的运行追加修订。不同运行的草稿保留在当前页面。关闭或刷新前先导出。草稿存在时，页面保护当前报告，直到打开对应的重算报告或明确放弃本页修改。
4. 独立核对新修订及其证据，准备对应的复核文件，然后执行下方命令。缺少新修订的复核时，Rust 会降低相应判断的可信状态并记录原因。网页只导出标注文件。

```sh
"$CARGO_TARGET_DIR/debug/robot-failure-lens" audit \
  launches.json downloaded-annotations.json datasets.json reviewed-revisions.json > recalculated-report.json
```

在原页面选择「打开本地报告」，打开 `recalculated-report.json`。重算应使用原启动清单、原数据集映射和相同的运行定位。运行判定、批次和 A/B 统计均由最新 Rust 输出提供。打开匹配导出文件的新报告之前，页面显示「统计待更新」。
