# 星屿开发与本地排查

这是 Linux 上的 Rust 和 GTK 4 项目。启动入口在 src/main.rs，组件、共享、运行环境和版本更新分别见 src/catalog.rs、src/sharing.rs、src/runtimes.rs 和 src/upgrade.rs。界面代码在 src/ui.rs 与 src/ui/ 中。

## 排查启动失败

从游戏设置的「记录与版本」复制日志路径。也可在数据目录的 library.json 中按游戏名定位当前版本的 id，读取 logs/ 下的对应 .log 文件。数据目录按 STARISLE_HOME、XDG_DATA_HOME/starisle、~/.local/share/starisle 的次序确定。前两项使用绝对路径。核对 runner、指定的程序、前缀、工作目录、显示模式和共享清单。日志只保留该版本最近一次的输出，再次复现前注意保存。

使用共享功能后，零字节占位文件可能是正常状态。先查看 shares/ 下对应 ID 的清单、组件对象与挂载情况。恢复请使用界面中的「恢复原件」。历史版本保留各自的 ID。沿用的旧前缀可能由多个版本共用。

## 排查停止游戏

界面和会话校验见 src/ui/stop.rs。每次启动的独立子进程管理、私有控制通道和 pidfd 校验见 src/launch/session.rs。禁止按全局进程名或前缀批量结束游戏。共用前缀中，检查启动程序是否已退出、进程树中是否仅剩 Wine 服务。时长结算和退出备份在 src/ui.rs 的 monitor 内完成。隔离测试见 tests/session.rs。运行器测试可将 STARISLE_TEST_BINARY 指向当前构建的星屿绝对路径，以同时验证真实会话管理和强制结束。

## 排查存档问题

存档管理入口在 src/ui/save_ui.rs。识别逻辑见 src/saves/detect.rs，备份写入和历史索引见 src/saves.rs，恢复和失败回滚见 src/saves/restore.rs，自动清理和勾选删除见 src/saves/retention.rs。核对游戏编号、save_dir、library.json 中的 saves 配置、save-index 下的本地清单以及备份盘上的位置标记。用户存档、清单和备份仓库均属于私有数据。测试请使用临时目录中的模拟存档。

运行环境的下载和续传见 src/runtimes/transfer.rs。分段缓存以安装包的 SHA-256 区分，位于 runners/ 下对应分支的 .partial-* 目录。请勿在公开报告里附上含临时访问参数的下载地址。

## 多层目录和合集

查找启动程序和子目录分组见 src/import.rs，选择窗口在 src/ui/dialogs/collections.rs。每个来源优先查找三层，找到可用入口后停止深入该分支。若压缩包仅有一个顶层目录且前三层找不到启动程序，会额外检查第四层。拆分同一个压缩包时，多个条目共用一次解压和一次校验。仅在所有子游戏入库后才清理原包。package_member 用于识别子目录，不能作为删除授权。迁移时按 install_dir 确认安装根目录，存档历史仍按程序所在目录记录。回归用例见 src/tests/nested.rs。

嵌套导入见 src/import/inner.rs 和 src/ui/dialogs/inner.rs。外层没有直接入口时才列出内层包，只展开一层。临时目录随预览和导入任务释放，内外层共用解压上限。只选部分、任何内层包未入库或外层有额外文件时必须保留原包。测试见 src/tests/inner.rs 和 src/tests/encrypted.rs。

## 加密压缩包

密码对话框在 src/ui/dialogs/password.rs。src/archive/password.rs 的密码只在本次扫描和展开期间使用，禁止将其写入日志、命令行、游戏元数据或配置。src/archive/seven.rs 通过标准输入传密码，从标准输出读取解压数据。文件路径与写入由星屿检查。默认测试依赖 7-Zip，使用模拟数据。BCJ2 与 AES 组合可能在读取清单时触发 libarchive 的 Damaged 7-Zip archive 错误。仅对此类解码错误启用 7-Zip 复核，不允许因路径、链接、大小或写入校验失败而切换解码器。资源路径按原始字节处理，启动程序路径仍需能写入 JSON。相关回归和额外的 RAR 验证见 src/tests/encrypted.rs。

## 运行器清理

运行器使用时间记录在 library.json 的 runtime_history 中。仅记录星屿成功创建启动进程后解析到的版本，历史未知时按首次检测时间计算。卸载清单、引用切换和占用统计见 src/runtimes/manage.rs 和 manage/。确认页见 src/ui/runtime_ui/management.rs。测试卸载时同时隔离 HOME、XDG_DATA_HOME 和 STARISLE_HOME，确保测试回收站、运行器和游戏库都属于临时目录。

## 统一存放与来源清理

启动器设置的 game_dir 与旧的 archive_dir 分开保存。前者需要用户显式选择并校验硬盘标记。导入事务见 src/storage/managed.rs，保存顺序见 src/ui/updates.rs。来源授权只在本次导入中有效，不能从游戏库的 origin 推导删除操作。必须先校验副本、提交游戏库，再清理成功入库项目的来源。测试只用隔离目录中的可丢弃文件。

默认目录只提供初始选择。导入菜单、拖放和逐款覆盖在 src/ui/dialogs.rs 解析，各游戏通过当前扫描的 Source 传递目标，禁止临时改写全局默认值。批量迁移在 src/storage/managed/bulk.rs 与 src/ui/disks/bulk.rs。预览不能恢复共享文件或移动游戏。确认后逐版本校验并持久化，每次提交后只清理本次已确认的目录。历史压缩包路径不参与删除。回归测试见 src/storage/tests/migration.rs。

## 多硬盘和迁移排查

先使用 `./starisle --check-data` 检查。数据迁移后从最初目录的 .starisle-location.json 定位当前数据目录。核对 .starisle-data、游戏盘的 .starisle-library 标记以及硬盘实际挂载位置。不得把旧副本误认为最新进度。不要手动修改历史存档索引，恢复时按旧数据目录和 past_dirs 解析路径。

目录监控和文件任务入口位于 src/ui/disks.rs。复制、校验和切换见 src/storage/moves.rs 与 data.rs，通用去重和清理见 dedup.rs 与 clean.rs。诊断包导出代码在 src/diagnostics.rs。测试使用隔离的 STARISLE_HOME 和临时游戏总目录。需要验证写时复制时将 TMPDIR 指向支持去重的测试盘并设置 STARISLE_REQUIRE_COW=1。

## 文件共享和去重

导入共享仅由本次勾选授权。src/ui/updates.rs 先提交导入，再由 src/sharing/automatic.rs 登记组件并复核当前游戏。整文件去重只允许本次确认的游戏作为写入目标。更新名称的选择独立于启动设置和存档，见 src/upgrade.rs 的 Choices。隔离测试见 src/tests/automatic.rs。

引擎探测见 src/import/engines.rs，组件白名单在 src/catalog.rs。通用扫描、文件布局和内核去重分别在 src/storage/dedup/scan.rs、layout.rs、apply.rs。通用去重保留原路径，不使用占位文件或硬链接。已共享区段、仓库净节省和磁盘实测差值的口径不同。验收时使用临时模拟文件验证重新扫描、单独写入和已变化文件的处理。不要对用户游戏执行测试性写入。

## 游戏移出与删除

界面见 src/ui/uninstall.rs，清单和执行见 src/storage/managed/uninstall.rs。仅删除用户确认的安装版本。保留版本先恢复，删除版本只处理其安装目录和对应 shares 清单。不要在移出流程中删除公共仓库对象。检查已登记路径、硬盘标记、存档和前缀引用，复查后提交游戏库，再清理文件。使用 src/tests/uninstall.rs 内的临时游戏做回归。

## 构建和验证

```bash
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
cargo build --locked --release
STARISLE_HOME="$(mktemp -d)" dbus-run-session -- ./target/release/starisle
```

游戏库滚动和局部刷新见 src/ui/browsing.rs。先构建正式版，再在有图形显示的环境中运行 `STARISLE_HOME="$(mktemp -d)" STARISLE_TEST_BINARY="$PWD/target/release/starisle" dbus-run-session -- cargo test --locked --release --bin starisle library_shows_all_matching_games -- --ignored`。自定义构建目录时调整程序路径。用例覆盖超过原分页上限的游戏、选中、收藏、搜索、分类切换、主动查看详情和返回、模拟游戏启动和退出。

上面代码块的最后一条命令在独立的临时数据目录和 D-Bus 会话内启动，适合测试导入与更新。使用自建模拟游戏和前缀。Git 仓库只备份软件项目，调试记录、真实游戏、存档、私有配置、前缀、组件仓库与运行器留在用户的数据目录。分享日志前检查用户名、私有路径和参数。

## 托盘与启动器更新

托盘注册和菜单在 src/ui/tray.rs。测试时使用独立 D-Bus 的模拟托盘服务，避免与用户会话冲突。软件更新页在 src/ui/updater.rs，安装和回退在 src/software.rs。验证替换时请在临时目录中使用程序副本。

发布 Linux x86-64 正式版时，先验证 GitHub Release 的两个安装包和 SHA256SUMS。私有仓库的 SSH 更新通道还需创建独立的 `updates/linux-x86_64/v主.次.修订` 分支，根目录只放与正式发布完全相同的三个文件。每个版本使用单独的无父提交，保留已发布版本。检查时记录提交号，下载后再次匹配。主分支不提交构建产物。

README.md 保持简短，详细用法写在 GUIDE.md。一键安装的入口是主分支 install.sh。保持正式版的 SHA256SUMS、包名、主程序、图标和桌面文件的包内路径兼容。在临时目录用 bash packaging/test-install.sh 验证本地和管道安装。

## 版本号约定

星屿使用三段版本号。第一段用于大版本换代，第二段用于重要功能更新，第三段用于错误修复。升高任一段时将后续段归零。请同步更新 Cargo.toml、Cargo.lock、README、GUIDE.md 和对应发布标签。界面从 CARGO_PKG_VERSION 读取启动器版本。

游戏名称保留原始目录名、压缩包名或用户编辑的名称。游戏自身的版本单独存放在 game_version，显示时使用 display_title 或 game_heading。游戏版本可为两段、三段或四段，保留作者写的前导零。识别逻辑见 src/game_version.rs 和 src/game_version/unity.rs。请区分游戏、引擎与启动器的版本。
