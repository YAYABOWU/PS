# 无敌 v3.0 · Rust 重写版

Photoshop 批量图片生成工具的 Rust 实现（单 crate：库 + 命令行 + 图形界面），
行为与 `WUDI` 目录下的 Python 版（`scripts/core.py`、`scripts/gui.py`）保持一致，
配置、模板、关键词、输出目录结构完全兼容。

## 目录结构

```
SS/
├─ Cargo.toml / Cargo.lock      # crate: wudi 3.0.0（lib + bin）
├─ wudi.exe                     # 已构建好的 release 可执行文件（cargo build --release 产物）
├─ config.json                  # 配置方案（与 Python 版同格式，支持 profiles）
├─ search-word.txt              # 当前搜索词
├─ templates/                   # PSD/PSB 模板（1.psd、2.psd）
├─ keywords/                    # 关键词文件（cities.txt 等）
├─ src/
│  ├─ main.rs                   # 入口：带参数走 CLI，不带参数启动 GUI
│  ├─ lib.rs
│  ├─ cli.rs                    # 命令行解析与执行（兼容 --flag 与 PowerShell 风格 -Flag）
│  ├─ com.rs                    # Photoshop COM 晚期绑定（IDispatch / GetActiveObject）
│  ├─ ps.rs                     # 批量引擎：检查模板、替换文字、自适应字号、导出、重试
│  ├─ imageops.rs               # JPG/WebP/PNG 后处理（缩放、背景合成、无损 WebP、PNG 优化）
│  ├─ keywords.rs / textio.rs   # 关键词读取（txt / csv / tsv / xlsx）与编码识别
│  ├─ search.rs / naming.rs     # 搜索词规则解析、命名模板与安全文件名、抽样
│  ├─ config.rs / paths.rs / report.rs / log.rs / util.rs
│  └─ gui/                      # egui/eframe 界面：mod / ui / dialogs / workers / theme / models
└─ tests/engine.rs              # 用假 Photoshop 对象驱动引擎的 38 个集成测试
```

## 构建与运行

环境：Rust stable（MSVC 工具链）+ VS Build Tools。cargo 位于 `%USERPROFILE%\.cargo\bin`。

```bat
cd /d C:\Users\Administrator\Desktop\SS
cargo test              :: 38 个引擎测试
cargo build --release   :: 生成 target\release\wudi.exe
copy /y target\release\wudi.exe wudi.exe
```

或直接双击 `build.bat` 重新构建并更新根目录的 `wudi.exe`。

- 双击 `wudi.exe`（或 `启动GUI.bat`）启动图形界面。
- `启动命令行.bat` 打开一个命令行窗口并打印帮助。

## 命令行用法

```
wudi [--cli] [选项]
  -p, --profile NAME        使用 config.json 中的配置方案（忽略大小写）
  -t, --templates LIST      模板文件名（逗号分隔或多次传入）
  -k, --keywords LIST       关键词文件名
  -o, --output DIR          输出目录
  -s, --search LIST         搜索词或规则（如 "城市名 => 城市"）
  -f, --format FMT          输出格式: jpg / png / webp
      --layout LAYOUT       目录结构: by_keyword / flat / by_template
      --skip-existing       跳过已存在的输出图片
      --auto-fit            长词自动缩小字号
      --check-only          只读检查模板（不导出）
      --limit N             只处理前 N 个关键词
      --sample MODE         抽样模式: first / longest（配合 --limit）
      --preview             预览模式：首个模板 + 首个关键词输出到 outputs_preview
  -y, --yes                 已存在输出图片时直接覆盖
  -h, --help                显示帮助
```

也兼容 PowerShell 风格参数：`-Profile -Templates -KeywordsFile -OutputDir -SearchWords
-SkipExisting -AutoFit -CheckOnly -Limit -Preview`。
参数错误退出码 2；运行失败（含无法连接 Photoshop）退出码 1；`--help` 退出码 0。

项目根目录定位顺序：环境变量 `WUDI_ROOT` → 可执行文件所在目录（或向上找到含
`config.json`/`templates` 的目录）→ 当前工作目录。所以把 `wudi.exe` 放在任意
包含 `config.json` 的项目根目录即可独立运行。

## 图形界面

浅色主题 egui 界面（v3.2 视觉改版），功能与 Python 版一致，布局为「顶栏 + 右侧常驻运行面板 + 左侧可滚动设置区」，在 1320×900 默认尺寸与 1100×720 最小尺寸下均完整显示：

- 顶栏：品牌标识、版本徽标、配置方案下拉与保存/删除方案按钮。
- 左侧设置区（卡片式，圆角 + 柔和阴影 + 强调色标题条）：
  - 目录设置：三行目录输入（彩色圆点区分模板/关键词/输出）+ 浏览按钮。
  - 模板 / 关键词文件：工具按钮 + 双栏勾选列表，标题带已选数量徽标。
  - 输出设置：格式（JPG/PNG/WebP）与目录结构改为分段选择器；命名规则、背景色色块；
    选项与 Photoshop 行为改为开关控件；底部为「预计生成」提示条。
  - 搜索词规则：多行输入 + 保存/重新加载 + 行数提示。
- 右侧运行面板（滚动设置时始终可见）：
  - 运行控制：整行主按钮（运行时切换为「停止任务」）、2×2 次要操作按钮、
    大号百分比 + 进度条 + 状态行。
  - 运行日志：浅色控制台风格日志区（高度随窗口自适应），底部为查看日志 / 打开输出目录 / 打开预览目录 / 清空输出目录。
- 对话框：圆角卡片 + 半透明遮罩 + 图标徽标。
- 字体：优先加载系统「微软雅黑」常规体与粗体（`msyh.ttc` / `msyhbd.ttc`），标题使用真正的粗体字形。
- 启动时强制锁定浅色主题（`ThemePreference::Light`），不受系统深浅色设置影响；
  窄窗口下开关行自动换行、目录行按钮不超出卡片。
- 修复了 Windows 下 `canonicalize` 带来的 `\\?\C:\...` 规范路径前缀：模板/关键词/输出目录输入框
  及日志中统一显示为 `C:\Users\...\templates` 形式。
- 界面逻辑（配置读写、校验提示文案、命名回退、覆盖确认、结束提示等）对齐 Python 版。

## 与 Python 版的关系

- 配置、模板、关键词、输出目录、`logs/wudi_report.csv`、`logs/failed.txt`、
  `logs/wudi_error.log` 的格式与路径约定不变，两边可共用同一份项目数据。
- 原 `WUDI` 目录下的 Python 脚本、`无敌.exe`、Python 测试与文档均保持原样未改动。
- 本目录复制了一份 `config.json`、`search-word.txt`、`templates/`、`keywords/`，
  因此可以脱离 `WUDI` 独立运行。

## 验证情况

- `cargo test`：38 个集成测试全部通过（假 Photoshop 宿主，覆盖替换/多列/隐藏与锁定图层/
  智能对象提示/自适应字号/跳过已存在/已打开模板跳过/断开中止/重试/报告与失败清单/
  jpg·png·webp 导出参数与后处理/命名与布局/搜索规则/路径前缀清理/含命令行元字符路径打开等）。
- 全方位复查修复（2026-12-19 第二轮检测）：
  1. “仅重试失败项”在失败清单中的模板或关键词不在当前目录时提前返回，不再破坏界面已勾选状态
     （改为先计算、校验通过后再一次性提交）；
  2. “粘贴 / 编辑关键词”对话框的错误提示（文件名为空、内容为空、文件不存在、读取失败）
     改为跨帧保留，不再一闪而过；
  3. 命令行搜索规则构造失败提前返回时，也会恢复 Photoshop 的 DisplayDialogs 设置并关闭自启实例；
  4. “打开输出目录 / 打开所在目录”由经 shell 的 start 调用改为 ShellExecuteW，
     路径含 & ( ) ^ 等字符不再出错；
  5. 批量运行期间禁用输出格式 / 目录结构 / 画质 / 最大宽高 / 命名规则 / 背景色输入框；
  6. 清理 COM 断连判断冗余分支与批量引擎中遗留的无用变量。
  回归：--help、非法参数（exit 2）、未知方案（exit 1）、--check-only 连接 Photoshop 20.0.9 实测正常；
  GUI 冒烟启动正常。
- 真实 Photoshop 20.0.9（连接运行中实例，不关闭它）端到端验证通过：
  `--check-only` 检查 1.psd/2.psd 正确识别文字图层、隐藏图层与智能对象；
  `--preview`、JPG 批量（2 模板 × 2 关键词）、WebP（Photoshop 导出 PNG 后无损转码）、
  PNG 直出均成功，输出图片文字替换正确，报告与日志正常。
- 修复了两处真实 COM 兼容问题（此前只在假对象上测过）：
  1. `GetIDsOfNames`/`Invoke` 的 `riid` 必须传 `IID_NULL`，否则 Photoshop 返回
     `DISP_E_UNKNOWNINTERFACE`（“未知接口”）；
  2. `Export` 第 3 个参数必须是 `VT_DISPATCH`（IDispatch 对象），传 `VT_UNKNOWN`
     会报“非法参数 - 参数 3 - 应为对象 [Adobe Photoshop]”。
- GUI 启动冒烟测试通过（窗口标题“无敌 - Photoshop批量图片生成工具 v3.0”，响应正常）；
  通过 GL 帧缓冲自截图核对 1320×900 / 1100×720 两种尺寸：浅色主题、目录路径无 `\\?\` 前缀、
  右下角按钮与输出设置开关行均完整显示无裁切。

## 说明

- 仅在 Windows 上验证；COM 驱动为 Windows 专用，非 Windows 平台提供返回错误的占位实现。
- 测试时若 Photoshop 弹出模态对话框（例如“生成器出现问题”），COM 调用会被系统拒绝并报
  “消息筛选器显示应用程序正在使用中”，关闭该对话框即可恢复。
