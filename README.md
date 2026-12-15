![Uni Text Edit 概念图：超大文件，按需加载，即开即看，搜索命中，直接高亮](docs/assets/concept.webp)

# NKG Uni Text Edit

按需读取超大文本，边搜索边显示结果。支持双栏对比文件或搜索结果、浏览 JSON/XML 结构，以及把编辑内容另存为新文件。

## 安装与使用

[下载 Windows x64 压缩包](https://github.com/NKG-Studio/nkg-uni-text-edit/releases/latest)，解压后运行 `nkg-text-viewer.exe`。

- 把文件拖进窗口，输入关键词，点击搜索结果跳到原文。
- 按 `Ctrl+E` 编辑完整的 UTF-8 行，按 `Ctrl+Shift+S` 另存副本。超长行片段和损坏的 UTF-8 行只读。
- 在程序目录打开 PowerShell，可以直接搜索日志或对比两个文件：

```powershell
.\nkg-text-viewer.exe 'D:\logs\app.log' --search 'ERROR'
.\nkg-text-viewer.exe 'D:\logs\old.log' 'D:\logs\new.log'
```

从源码启动：安装 Rust 后，在仓库根目录运行 `cargo run --release -p nkg-desktop -- README.md`。
