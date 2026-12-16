![Uni Text Edit 概念图：超大文件，按需加载，即开即看，搜索命中，直接高亮](docs/assets/concept.webp)

# NKG Uni Text Edit

按需读取超大文本，边搜索边显示结果。支持双栏对比文件或搜索结果、浏览 JSON/XML 结构，以及把编辑内容另存为新文件。

## 安装与使用

[下载 Windows x64 压缩包](https://github.com/NKG-Studio/nkg-uni-text-edit/releases/latest)，解压后运行 `nkg-text-viewer.exe`。

- 把文件拖进窗口，输入关键词，点击搜索结果跳到原文。
- 按 `Ctrl+E` 在正文中编辑，支持跨行剪切和粘贴。按 `Ctrl+Z` 撤销，`Ctrl+Y` 重做，`Ctrl+Shift+S` 另存副本。
- 再按 `Ctrl+E` 查看原文，编辑稿会保留。搜索和结构索引仍对应原文；要搜索修改后的内容，请打开保存的副本。
- 复制和剪切单次最多 64 MiB，超过上限会保留选区并提示。直接删除或替换选区不受这个限制。
- 在程序目录打开 PowerShell，可以直接搜索日志或对比两个文件：

```powershell
.\nkg-text-viewer.exe 'D:\logs\app.log' --search 'ERROR'
.\nkg-text-viewer.exe 'D:\logs\old.log' 'D:\logs\new.log'
```

从源码启动：安装 Rust 后，在仓库根目录运行 `cargo run --release -p nkg-desktop -- README.md`。
