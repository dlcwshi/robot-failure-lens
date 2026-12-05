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
