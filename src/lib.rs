//! 无敌 v3.0 —— Photoshop 批量图片生成工具（Rust 重写版）。
//!
//! 模块划分与原 Python 版一一对应：
//! - `paths` / `config` / `textio` / `util`：路径、配置、编码与通用工具
//! - `naming` / `search` / `keywords`：命名规则、搜索词规则、关键词表（txt/csv/tsv/xlsx）
//! - `imageops`：导出后的 JPG / PNG / WebP 后处理（合成背景色、缩放、压缩）
//! - `ps`：批量生成引擎（与 Photoshop 通过 `PsHost` 抽象解耦，便于测试）
//! - `com`：Windows COM 晚期绑定，真正驱动 Photoshop
//! - `report` / `log`：运行报告与日志
//! - `cli`：命令行入口；`gui`：图形界面（egui/eframe）

pub mod cli;
pub mod com;
pub mod config;
pub mod gui;
pub mod imageops;
pub mod keywords;
pub mod log;
pub mod naming;
pub mod paths;
pub mod ps;
pub mod report;
pub mod search;
pub mod textio;
pub mod util;
