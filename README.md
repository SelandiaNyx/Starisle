# 星屿 Starisle

把不同硬盘上的游戏放进同一个 Linux 游戏库。每款游戏都能单独选择 Proton、Wine 或 Linux 原生启动，还能自动备份存档、统计游玩时间和清理重复文件。

## 一键安装

在 **Linux x86_64** 的终端里复制并运行这一行，无需 sudo。

```bash
curl -fsSL https://raw.githubusercontent.com/SelandiaNyx/Starisle/main/install.sh | bash
```

[安装脚本](https://github.com/SelandiaNyx/Starisle/blob/main/install.sh)会下载最新正式版，核对 SHA-256 后安装到 `~/.local/bin/starisle`。完成后在应用菜单搜索 **星屿** 或 **Starisle**。

需要 Bash、curl、tar 或 bsdtar、GTK 4 和 libarchive。已在 Arch Linux 验证。其他发行版请先看[兼容性说明](COMPATIBILITY.md)。也可以直接下载[免安装包或 Arch 软件包](https://github.com/SelandiaNyx/Starisle/releases/latest)。

## 启动第一款游戏

1. 点击 **导入游戏**，选择游戏目录、启动文件或压缩包。批量导入时选上级目录。加密包可共用密码，密码不同的包会单独询问。加密 7z 和 RAR 需要安装 7-Zip。
2. Windows 游戏默认使用 Proton。在 **运行环境** 中安装 Proton 和 umu-run，或在 **游戏设置** 中选择 Wine。Linux 原生游戏可直接启动。
3. 选中游戏，点击 **启动游戏**。想把存档备份到另一块硬盘，可以在 **存档管理中心** 选择位置。

V1.10.1 的网格和列表直接显示所有匹配的游戏，滚动到底即可浏览全部结果。启动游戏后，按钮会变成 **[停止游戏](GUIDE.md#停止游戏)**。游戏卡住时可以单独结束它。强制结束可能丢失未保存的进度。

导入时优先查找前三层的启动文件。遇到多个子目录，或压缩包里还有游戏压缩包时，可[选一款或拆成合集](GUIDE.md#导入与启动)。直接拖入最外层的包即可。

在 **启动器设置 → [默认游戏存放目录](GUIDE.md#游戏存放目录)** 选择常用硬盘。导入时可临时换位置，批量导入还能逐款指定。**指定目录后，入库成功会移动所选游戏文件夹或删除完整导入的原包。拆分合集只选部分时保留原包。** 已入库的游戏可在 **硬盘与空间 → 一键迁移游戏** 统一搬走。

单款或批量导入时可勾选 **[导入后自动共享文件](GUIDE.md#文件共享与一键恢复)**，默认关闭。回收组件后请通过星屿启动，可在「文件共享」恢复原件。数据块深度扫描需手动运行。

更新游戏时可逐款选择 **保留旧版名称** 或 **使用新版名称**。版本号按新版文件识别。

可在游戏列表点击 **[批量删除](GUIDE.md#移出和删除游戏)**，或在单款游戏设置中选择 **移出或删除**。默认只移出游戏库。直接删除已共享的游戏文件无需先恢复原件，公共仓库保留。

![星屿游戏库，展示不同启动方式和游戏版本](preview.png)

[完整使用指南](GUIDE.md) · [存档备份](GUIDE.md#存档管理中心) · [文件共享与恢复](GUIDE.md#文件共享与一键恢复) · [源码构建](GUIDE.md#文件和开发) · [最新正式版](https://github.com/SelandiaNyx/Starisle/releases/latest)
