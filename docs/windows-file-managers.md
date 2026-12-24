# Windows 文件管理器与快速切换

[社区需求 #95](https://github.com/Surfire/Lumen/issues/95) 的首个适配对象是 Arke。要使用它，请在 Arke 中开启「用 Arke 打开文件夹」，并保持至少一个主窗口打开。Lumen 不会修改 Windows 默认程序、扫描安装目录或运行注册表里的命令。

## 已核对的接口

依据 Arke 的 [v1 集成协议](https://github.com/Koimsurai/Arke/blob/b5cf70eb8de11f808218fb048af3ad75736f0d2c/docs/integration.md)、[Windows 文件夹注册方式](https://github.com/Koimsurai/Arke/blob/b5cf70eb8de11f808218fb048af3ad75736f0d2c/crates/core/src/folder_handler.rs) 和 [WM_COPYDATA 实现](https://github.com/Koimsurai/Arke/blob/b5cf70eb8de11f808218fb048af3ad75736f0d2c/third_party/gpui-pre-windows/src/window.rs)，可通过两种方式传递同一份 UTF-8 JSON。手工诊断可使用以下命令，示例以 PowerShell 7 和本机已知的 Arke 安装目录为准。

~~~powershell
.\arke.exe --api '{"v":1,"cmd":"state","selection":false}'
.\arke.exe --api '{"v":1,"cmd":"open","path":"D:\\Work","select":["report.pdf"]}'
~~~

Lumen 只使用后台线程与现有窗口交换 WM_COPYDATA 消息，标记为 0x454B5241。它检查 ArkeWindow 所属进程的完整映像路径与当前账户 Folder 的 open 命令是否一致，支持 arke.exe 和 arke-arm64.exe。回包需匹配请求窗口、进程和协议版本。窗口消息的 wParam 由发送方提供，不具备身份认证能力，因此返回值始终作为外部输入处理。

- 在文件夹中显示时传父目录和单个名称，文件夹本身和压缩包也会被选中。仅当 Arke 明确返回 ok 为 true 才结束请求。这只能证明请求获接收，无法证明窗口已完成选中。
- 打开与保存对话框只读取活动窗口、活动标签、活动窗格的 folder 路径。请求关闭选区信息。仅接受本地盘符路径，再与 Explorer 共用目录、云占位及重解析点核验和去重逻辑。虚拟目录、归档内部、网址、UNC 和映射网络驱动器不会作为 Arke 候选。
- 未配置、无窗口、UIPI 阻止、协议不支持、消息超时或回包超过 256 KiB 均走原生路径。显示位置调用 SHOpenFolderAndSelectItems，快速切换保留 Explorer 候选。每个请求等待 250 ms，无自动重试。超时前若 Arke 已受理却未回复，两个窗口可能同时出现。Windows 仍可按系统文件夹关联把原生请求交给其他处理器。

## Windows 11 验收

1. 开启 Arke 文件夹关联。在多个窗口、标签和双窗格之间切换。每次在打开与保存对话框中唤起 Lumen，应先看到置顶目录，再看到当前活动路径。与 Explorer 重复的路径只显示一次。
2. 从搜索结果对含空格、汉字或 & 的文件、文件夹与 ZIP 执行「在文件夹中显示」。确认父目录与选中项正确。检查保存对话框原文件名未变。
3. 分别关闭 Arke、关闭关联、切到归档内部、选择仅联机的 OneDrive 目录。确认原生候选仍可用且被动探测没有新增云下载。
4. 在 Explorer 多选后按空格，在结果返回前切标签、按 Esc 或重新唤起搜索框。旧结果不得打开预览或抢回焦点。
