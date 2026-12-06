# Robot Failure Lens

本地 LeRobot v3.0 定位工具。给定数据集目录和 episode 编号，输出各相机的 MP4 区间与对应动作行。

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

## 中文离线报告

报告页读取上面的 Rust `audit_report` v1 JSON。可以从批次汇总筛查运行，检查 A/B 是否可比较，并逐条展开证据、来源时间和问题。批次问题单列，分母未知和比例 0% 分开显示。

使用 Node.js 20 或以上构建。TypeScript 版本由 `package-lock.json` 固定。构建目录须为空，并位于代码仓外。

```sh
cd web/report
npm ci
npm run check
rb_report_dir="$(mktemp -d)"
npm run build -- "$rb_report_dir"
```

在支持本地静态文件的浏览器中直接打开输出目录的 `index.html`，再选择「打开本地报告」。把输出目录作为整体移动，保留相邻的 CSS 和 JavaScript 文件。使用时无需服务器、网络、Node.js 或 Python。文件内容仅在当前页面中读取。

若要打开即显示预先选定的样例，在另一个空目录构建时添加 `--sample /absolute/path/to/report.json`。样例内容会写入本地输出目录的 `sample.js`，随输出目录一同复制。页面可切换到其他报告，也可返回内置报告。选择版本不支持或损坏的文件时，页面提示原因。有标注草稿时保留当前报告和草稿。

视图直接显示 Rust 提供的统计、判断及问题。上游报告生成仍使用原有 `audit` 与 `locate` 命令。

### 视频和动作定位

对需要查看的每个 Episode 从生成 audit 报告时使用的同一份本地数据集导出回放数据。

```sh
"$CARGO_TARGET_DIR/debug/robot-failure-lens" replay /absolute/path/to/dataset 1 > episode-1.json
```

在离线报告中展开对应运行，选择「查看视频与动作」或证据下的「定位此片段」。打开相应的回放 JSON，再选择相机和原始 MP4。已校验的同一原片可以在相邻运行之间复用。可用滑块、上下一帧或点击曲线逐帧定位。证据范围的右端点不计入片段。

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
