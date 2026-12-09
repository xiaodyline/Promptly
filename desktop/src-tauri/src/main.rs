// 发布版本不额外打开控制台；探针子进程通过继承的管道返回结果。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if !promptly_lib::run_worker() {
        promptly_lib::run();
    }
}
