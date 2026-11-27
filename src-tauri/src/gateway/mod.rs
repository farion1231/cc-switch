//! 统一网关的共享类型、策略校验与持久化边界。
//!
//! 网关是现有直连、路由和聚合之外的独立路径；本模块不读取也不改写旧
//! `ProviderRouter` 的运行状态。

pub mod auth;
pub mod catalog;
pub mod executor;
pub mod import;
pub mod local_store;
pub mod planner;
pub mod policy;
pub mod service;
pub mod state;
pub mod types;
