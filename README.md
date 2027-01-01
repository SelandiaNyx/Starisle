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

想把新游戏统一放到另一块硬盘，可在 **启动器设置 → [游戏存放目录](GUIDE.md#游戏存放目录)** 选择文件夹。**启用后，成功入库会直接删除源压缩包或原游戏文件夹。** 留空即可保留来源。

![星屿游戏库，展示不同启动方式和游戏版本](preview.png)

[完整使用指南](GUIDE.md) · [存档备份](GUIDE.md#存档管理中心) · [文件共享与恢复](GUIDE.md#文件共享与一键恢复) · [源码构建](GUIDE.md#文件和开发) · [V1.3.0 发布记录](https://github.com/SelandiaNyx/Starisle/releases/tag/v1.3.0)
