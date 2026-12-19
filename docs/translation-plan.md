# 本地翻译（英 / 日 → 中）方案

在文字识别窗口中加入离线翻译，把识别出的英文或日文译成简体中文。引擎和模型来自 Firefox 翻译（Mozilla Bergamot），模型随安装包提供。首批支持 macOS（Apple Silicon、Intel）和 Windows x64，Linux 之后再做。第 2–4 步已实现（见“实施顺序”），本文同时记录实现时的调整。

## 已定

- **模型随安装包提供**，离线即可使用，运行时不联网。
- **模型**，都是 Firefox 已发布的版本：
  - 英→中：`en-zh` base-memory，解压后约 44 MB。
  - 日→英：`ja-en` base，约 60 MB（桌面版，Flores BLEU 25.9，COMET 0.864）。
- **日→中**：调用 bergamot 的 `pivotMultiple`，在内存中串联日→英和英→中两个模型。
- **体积**：引擎加两个模型，解压后约 105 MB，gzip 后约 80 MB。
- **按性能选语言**：翻译子进程直接用 C++ 编写，链接 bergamot 库，不加 Rust FFI 层。Kiri 主进程这一侧（文本预处理、进程管理、界面）仍然用 Rust，这部分本来就是 Rust 代码。

## 可行性验证结果（2026-12-19）

两个平台都已编译通过并实测。补丁合并为 [`translate/patches/0001-macos-windows-build-fixes.patch`](../translate/patches/0001-macos-windows-build-fixes.patch)，测试程序是 [`translate/bench/bench.cpp`](../translate/bench/bench.cpp)。

### macOS

在 Apple M6（12 核，32 GB 内存，macOS 27.2，Xcode clang 21）上，编译了 `mozilla/translations` 提交 `69c16b73` 的 `inference/`，Release 构建，最低系统版本 macOS 14，单线程 `BlockingService`。

**能编译**：要打上述补丁，再加两个编译参数：
- `CMAKE_POLICY_VERSION_MINIMUM=3.5`：CMake 4 不再兼容依赖库里的旧写法。
- `SSPLIT_USE_INTERNAL_PCRE2=ON`：编译时会联网下载 pcre2 10.39 的源码，正式实施时改为把源码包固定在项目里。补丁已让 pcre2 继承最低系统版本和运行库设置。

macOS 相关的补丁有四处：zlib 在新版 SDK 下把 `fdopen` 定义成了 NULL；sentencepiece 有一处 `constexpr` 枚举越界；`ExceptionWithCallStack` 用了变长数组；bergamot 自身的源码在 ARM 上没有定义 `ARM` 宏，导致走了 SSE 分支。

**产物**：可执行文件 10 MB，只依赖 Accelerate、libiconv、libc++ 和 libSystem，都是系统自带的。

**速度**（多次运行，稳定）：

| 场景 | 首次 | 之后 |
| --- | --- | --- |
| 加载 en-zh / ja-en 模型文件 | 45–75 ms / 52–60 ms | 不再加载 |
| 英→中，3 句短句 | 53–62 ms（含首次建图） | 25–27 ms |
| 只翻 1 句英文 | 36–41 ms | 15 ms |
| 日→英→中，3 句短句 | 92–96 ms | 57 ms |
| 英→中，约 1,500 字符 | — | 121 ms |

从启动进程到拿到第一句英文译文约 0.1 秒，远好于“首次 ≤ 1 秒、之后 ≤ 150 毫秒”的目标。

**内存**（物理占用，加载后稳定，不是瞬时峰值）：

| 状态 | 占用 |
| --- | --- |
| 读入两个模型文件后、首次翻译前 | 147 MB |
| 只用 en-zh，首次翻译后 | 300 MB |
| en-zh 和 ja-en 都用过 | 675–690 MB |
| 换成 ja-en base-memory 版 | 600 MB |

每个模型在首次翻译时建立计算图，会额外占用 230–290 MB，这是真实占用，`malloc_zone_pressure_relief` 也释放不了。配置里的 `workspace` 不起作用，因为 bergamot 写死了 5 MB。ja-en 的 base-memory 版能省约 75 MB，译文质量在测试句上与 base 版相近。

**对方案的影响**：
- 速度没有问题，内存是主要成本。所以改为**每次翻译启动一个进程，翻完立即退出**，并且只加载本次用到的模型：英文请求时子进程峰值约 300 MB，日文约 690 MB，几百毫秒内就全部释放，空闲时占用为零。代价是每次都要重新加载模型：按上表估算，英文约 0.1–0.15 秒，日文约 0.2–0.25 秒，仍然远低于目标。
- ja-en 仍然选 base 版，更看重日文质量。如果以后要压内存，改用 base-memory 版只需要换模型文件。
- 译文里有两个问题需要后处理：
  - 中文句子里出现半角逗号（`Kiri,然后`），要把中文字符旁边的 `, : ; ? ! ( )` 换成全角。
  - 按键名被译出来了（`Enter` → “输入”），要把常见按键名（Enter、Esc、Tab、⌘、Ctrl、Shift 等）加入占位保护。

### Windows x64

在 Intel Core Ultra X7 358H（16 核，32 GB 内存，Windows 11 家庭版中文版）上，用 VS 2022 Build Tools（MSVC 19.44、自带的 CMake 和 Ninja）编译，静态运行库（`/MT`），与 macOS 同一份源码和测试程序。

**能编译**，但比 macOS 多遇到 6 个问题，都已解决：

| 问题 | 处理 |
| --- | --- |
| 中文 Windows 默认用 GBK（936）代码页读源码，Marian 又把警告当错误 | 编译参数加 `/utf-8` |
| Marian 开启了“警告即错误”，MSVC 对 ruy 等第三方代码报警告 | 对引入的第三方代码关闭：`/WX-` |
| 源码快照里没有 `.git`，Marian 生成版本头文件时报错 | 补丁：没有 `.git` 时写入固定的版本号 |
| pcre2 外部项目在 MSVC 下默认编成 Debug 版，库名也不对 | 补丁：指定生成器和 Release 配置，改用 `pcre2-8-static` 并定义 `PCRE2_STATIC` |
| cpuinfo 使用动态运行库，与其他部分的 `/MT` 冲突导致链接失败 | `-DCMAKE_POLICY_DEFAULT_CMP0091=NEW` |
| **没有 BLAS 库，首次翻译时直接中止**（退出码 0xC0000409） | `-DUSE_RUY=ON -DUSE_RUY_SGEMM=ON`，改用 ruy 做浮点矩阵乘法，不引入 MKL 或 OpenBLAS；补丁还把 `prod_blas.h` 里 GCC 专用的编译指令限定在 GCC/Clang 下 |

**指令集**：Marian 默认用 `BUILD_ARCH=native`，会编成 `/arch:AVX2`，在不支持 AVX2 的 CPU 上会直接崩溃。改用 `-DBUILD_ARCH=x86-64-v2` 编译兼容版本，int8 运算仍由 intgemm 在运行时选择 AVX512、AVX2 或 SSSE3。同一台机器上兼容版和 AVX2 版的速度没有可测出的差别，所以只发布兼容版。

**产物**：`kiri-bench.exe` 10.5 MB，只依赖系统自带的 KERNEL32、SHLWAPI、SHELL32、dbghelp，不需要 VC++ 运行库。

**速度**：

| 场景 | 首次 | 之后 |
| --- | --- | --- |
| 加载 en-zh / ja-en 模型文件 | 128–151 ms / 163–195 ms | — |
| 英→中，3 句短句 | 135–174 ms | 60–71 ms |
| 日→英→中，3 句短句 | 238–306 ms | 123–133 ms |
| 英→中，约 1,500 字符 | — | 295–314 ms |

**内存**（进程私有内存）：只用 en-zh 约 470 MB，两个模型都用过约 820 MB，比 macOS 各多约 130–170 MB。

### 每次翻译起一个进程的端到端耗时

从启动进程、加载模型、翻译 3 句，到进程退出，各测 5 次：

| 平台 | 英文 | 日文 | 目标 |
| --- | --- | --- | --- |
| macOS（Apple M6） | 约 120 ms（磁盘缓存未命中时首次 440 ms） | 215–225 ms | 英 ≤ 300 ms，日 ≤ 500 ms：达标 |
| Windows（Core Ultra X7） | 308–380 ms | 632–718 ms | 英 ≤ 500 ms，日 ≤ 800 ms：达标，日文余量较小 |

Windows 慢在加载模型和首次建图上，而“一次翻译一个进程”恰好每次都要付这笔开销。如果实际使用中觉得日文翻译慢，可以在翻译结束后让进程再等几秒才退出，连续翻译时就能复用；这可以等实测后再决定，第一版先保持翻完立即退出。

## 架构

```
Kiri 主进程（Rust，不加载任何翻译模型）
  识别窗口「翻译」
    → translate::Client
        ├─ 预处理：合并断行 → 判断语言 → 切分段落 → 用占位符保护 URL、路径等
        ├─ 每次点「翻译」启动一个 kiri-translate
        └─ 写入一个请求，关闭 stdin，读取 stdout 直到 EOF，等待进程退出
kiri-translate 子进程（C++，约 150 行，链接 bergamot-translator 静态库）
  ├─ 只加载本次需要的模型
  ├─ en → translateMultiple(en-zh)
  ├─ ja → pivotMultiple(ja-en, en-zh)
  └─ 写出结果后立即退出，内存全部还给系统
```

子进程以官方的 `inference/src/app/translator_cli.cpp` 为模板，保留它“读一次 stdin、翻译一次就退出”的模式，只是改用 `BlockingService`，并按语言选择模型。编译直接用 bergamot 自带的 CMake（`add_executable` 后链接 `bergamot-translator-source`），不用自己写构建桥接。

### 性能要点

1. **一次翻译一个进程**：加载模型很快（每个 45–75 ms），所以不让进程常驻。翻译完立即退出，空闲时不占内存；不需要空闲计时器，也不需要处理进程状态复用。
2. **只加载用到的模型**：英文只加载 en-zh，日文才加载 ja-en 和 en-zh。
3. **批量处理**：一次请求里的所有段落一起送进 `translateMultiple` 或 `pivotMultiple`，由 bergamot 做批处理和排序。
4. **不用临时目录**：模型文件按对齐要求（模型 256 字节，其余 64 字节）读入 `MemoryBundle`，直接从安装包里的只读文件加载，不像 OCR 那样先复制到临时目录。路径只经过 C++ 的 `std::filesystem`（Windows 上从 `GetCommandLineW` 取宽字符参数），不经过 Marian 的窄字符文件接口。注意：配置里仍要写 `vocabs` 两项占位名，Marian 用它给嵌入层命名，缺了会在首次翻译时崩溃。
5. **线程数**：统一用单线程的 `BlockingService`，不和截图主进程抢 CPU；单次请求上限 20,000 个字符，约 1,500 字符的英文在 Mac 上约 0.12 秒。长文本是否改用 `AsyncService`，等有实际需求再定。
6. **CPU 指令集**：在 Windows 和 Intel Mac 上，intgemm 会在运行时检测 CPU，自动选择 AVX512 VNNI、AVX2 或 SSSE3 的实现，一个可执行文件就能覆盖新旧 CPU。Apple Silicon 用 ruy 做 int8 运算，用 Accelerate 做浮点运算。
7. **取消**：主进程直接结束子进程，保证立即响应。

验收目标：

每次翻译都包含启动进程和加载模型，所以目标按单次端到端计：

| 平台 | 英文 200 字以内 | 日文 200 字以内 | 状态 |
| --- | --- | --- | --- |
| Apple Silicon | ≤ 300 毫秒 | ≤ 500 毫秒 | 测试程序实测约 120 / 220 毫秒，达标 |
| Windows x64 | ≤ 500 毫秒 | ≤ 800 毫秒 | 测试程序实测约 310–380 / 630–720 毫秒，达标 |

### 1. 新增 `translate/` 目录

`translate/` 不是 Cargo 包，日常的 `cargo check` 和 `check.sh` 都不会编译 C++。

```
translate/
  main.cpp            # 读一个请求 → 加载模型 → 翻译 → 写结果 → 退出
  NOTICE.txt          # 引擎、依赖和模型的来源与许可，随安装包分发为 translate-NOTICE.txt
  patches/            # 对上游源码的补丁
  bench/              # 可行性验证用的基准程序
```

上游源码约 550 MB，不放进仓库。`cargo xtask translate` 用 git 拉取固定提交（浅克隆加稀疏检出，只取 `inference/` 和 5 个子模块，以及 ruy 的 cpuinfo 子模块），核对提交号后打补丁，并把 `kiri-translate` 作为 bergamot 的一个 app 目标加入它的 CMake。git 按提交号校验内容，等同于固定版本。ssplit 原本会在 CMake 里联网下载 pcre2 且不校验，现在由 xtask 先下载 pcre2 10.39 源码包、核对 SHA-256，再解压到 ssplit 期望的位置，CMake 就不会再下载。源码和编译目录缓存在 `target/translate-engine/TARGET/`，补丁或提交号变了才重新拉取。

### 2. 文本预处理（`core/src/translate.rs`，Rust，可单独测试）

- **合并断行**：OCR 按视觉行切分。英文行之间补一个空格；行尾是 `-` 且下一行以小写字母开头时去掉连字符；日文行直接拼接；空行、项目符号（`•`、`・`、`-`、数字加点）和缩进变化视为分段。
- **判断语言**：统计 Unicode 文字范围。含平假名或片假名 → `ja`；拉丁字母占非空白字符的 60% 以上 → `en`；只有汉字 → 视为中文，提示“已是中文”，不翻译。用户也可以在界面上手动指定。
- **保护不该翻译的片段**：URL、邮箱、路径、组合键（`Ctrl+S`、`⌘C`）、功能键（F1–F24）和按键名（Enter、Esc、Tab 等）换成 `⟦n⟧`，翻译后再还原。实测 `⟦n⟧` 在英→中和日→英→中两条路径上都能原样保留；`{n}`、`【n】` 也行，`«n»` 会被改成引号。
  - 按键名只在按键语境里保护：日文原文中一律保护；英文里跟在 press、hit、tap、hold 之后，或后面跟着 key，或同一句里已出现过按键。这样 “Enter your name” 仍会正常翻译。
  - 版本号和数字不保护：模型本身就会原样保留，换成占位符反而影响译文。
  - 列表符号（`•`、`・`、`1.`、`2)`、`(a)`）留在原文外，翻译后再加回。
- **后处理标点**：把中文字符旁边的半角 `, : ; ? ! ( )` 换成全角。

### 3. 进程间协议

协议刻意保持简单，C++ 这边不需要任何序列化库。

一个进程只处理一个请求，用 EOF 作为消息结束，不需要分帧。

- 命令行参数：模型目录和源语言（`en` 或 `ja`）。模型目录由主进程根据安装位置算出。
- stdin：UTF-8 原文，每段一行，段内换行转义为 `\n`；写完即关闭。
- stdout：UTF-8 译文，每段一行，与输入一一对应。退出码 0 表示成功。
- 失败时 stderr 输出一行错误信息，退出码非 0。
- 主进程在启动子进程时记录这一次翻译的编号，用户已取消或已经重新翻译时，丢弃旧进程的结果。子进程只接收文本，不接触素材库、凭据或用户文件。

### 4. 资源准备与打包（xtask）

- `xtask/src/translate.rs` 的 `MODELS` 列出 7 个文件（两个模型、两个 shortlist、en-zh 的源语言和目标语言词表、ja-en 的共享词表），每个都有固定 URL（取自 Mozilla 模型注册表 `models.json`）和解压后的 SHA-256，下载和 `--offline` 逻辑复用 `prepare.rs` 的 `install()`。安装后统一改名为 `model.bin`、`lex.bin`、`srcvocab.spm`、`trgvocab.spm`、`vocab.spm`。
- `cargo xtask translate TARGET [--offline]`：准备模型、拉取并编译引擎，产物放在 `target/translate-runtime/TARGET/`。`--offline` 只用缓存。
- `package` 会自动调用它（遵循 `--offline`）；`mac-bundle` 只用离线缓存，第一次需先联网运行一次 `cargo xtask translate TARGET`。两者都像 `kiri-ocr-engine` 一样复制、签名 `kiri-translate`；Windows 的 NSIS 卸载脚本同步删除这些文件。Linux 包暂不包含翻译。
- 遵守 MPL-2.0：`translate/NOTICE.txt` 写明引擎、依赖和模型的来源提交与许可，与上游 `LICENSE` 一起分发为 `translate-NOTICE.txt` 和 `translate-LICENSE`。

## 平台适配

### macOS

- **按架构分别编译**：`aarch64-apple-darwin` 用 ruy 加 Accelerate，`x86_64-apple-darwin` 用 intgemm。Marian 的 `TargetArch.cmake` 不认 `CMAKE_OSX_ARCHITECTURES=arm64`，所以不交叉编译，各自在同架构的机器上编译；Intel 版暂未验证。最低系统版本设为 `CMAKE_OSX_DEPLOYMENT_TARGET=14.0`，与 Kiri 对齐。
- **指令集**：Marian 默认 `BUILD_ARCH=native`，在 Mac 上会编成 `-march=native`，只保证能在编译它的那台机器上运行。发布版固定为 `armv8-a`（Apple Silicon）和 `x86-64-v2`（Intel）。
- **安装位置**：`Contents/MacOS/kiri-translate`，模型放在 `Contents/Resources/models/translate/`。
- **签名**：用和主程序相同的 `KIRI_SIGNING_IDENTITY` 签名，并开启 hardened runtime。子进程不需要屏幕录制等隐私权限；它是独立可执行文件，不会改变主程序的 TCC 身份。
- **链接**：只链接 `Accelerate.framework` 和系统 libc++，不依赖 Homebrew 或其他动态库。用 `otool -L` 检查结果，作为打包门禁。

### Windows x64

- **编译**：MSVC 加 CMake 和 Ninja，设置 `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded` 静态链接运行库，安装包不用另带 VC++ 运行库。必需的参数：`/utf-8`、`/WX-`、`-DBUILD_ARCH=x86-64-v2`、`-DUSE_RUY=ON -DUSE_RUY_SGEMM=ON`、`-DCMAKE_POLICY_DEFAULT_CMP0091=NEW`（原因见可行性验证结果）。
- **矩阵运算**：int8 用 intgemm 并在运行时检测 CPU；浮点用 ruy，不依赖 MKL 或 OpenBLAS。Windows ARM64 首批不支持。
- **安装位置**：`kiri-translate.exe` 放在主程序旁边，模型放在 `models\translate\`，NSIS 安装脚本同步加入这两项。
- **进程管理**：
  - 用 `CREATE_NO_WINDOW` 启动，不弹出控制台窗口。
  - Windows 上创建进程比 macOS 慢，杀毒软件扫描还会增加首次启动时间。因为每次翻译都要起进程，Windows 验证时要专门测量单次端到端耗时。
  - 把子进程放进一个设置了 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的作业对象（Job Object）；Kiri 崩溃或被强制结束时，系统会自动结束子进程，不留下孤儿进程。
  - 取消时调用 `TerminateProcess`。
- **管道编码**：stdin 和 stdout 设为二进制模式（`_setmode(_O_BINARY)`），避免 CRLF 转换；正文全部是 UTF-8，不经过系统代码页。
- **路径**：模型路径通过宽字符 API 打开，用户名包含中文或日文时也能正常加载。
- **杀毒软件**：未签名的新可执行文件可能被 SmartScreen 拦截或扫描，首次启动可能变慢。发布时用与主程序相同的证书签名。

## 界面与设置

- 识别窗口按钮行加「翻译」（只在非二维码模式下显示）。点击后结果区下方展开只读的译文框；状态栏显示“正在本地翻译…”；运行中可以点「取消」。
- 源语言下拉框：自动、英、日，默认自动。另加「复制译文」。
- 「文字识别」设置页新增「本地翻译」开关，默认开启。
- 第一版不加截图工具栏按钮，不自动翻译，不把译文写入素材库，也不提供远程翻译或本地失败后的远程备用。

## 风险

- **上游补丁**：两个平台都需要给上游源码打补丁（`translate/patches/`），以后升级上游提交时要重新验证这些补丁。Windows 上的必需编译参数要固定写在 xtask 里，避免有人手动编译时漏掉，尤其是 `USE_RUY_SGEMM`：漏掉它照样能编译通过，但一翻译就崩溃。
- **Windows 速度**：日文端到端约 0.7 秒，接近 0.8 秒的目标，配置较低的电脑可能超出。
- **质量**：日→英→中会损失敬语和语气，对界面文字和短句够用，长段落偏弱。引擎被隔离在子进程和协议后面，以后换成其他模型时，界面和主进程不用改。
- **模型来源**：`firefox-translations-models` 已归档，模型改存在 Google Cloud Storage。用固定 URL 加 SHA-256 防止被替换，并在 Kiri 的发布资源里留一份镜像。
- **体积**：安装包增大约 80 MB（压缩后）。

## 实施顺序

1. **可行性验证**：macOS 和 Windows x64 都已完成（见上文结果）。
2. 已完成：`core/src/translate.rs` 的文本预处理、协议和进程管理（含 Windows 作业对象），加单元测试和真实引擎测试（`KIRI_TEST_TRANSLATE=引擎:模型目录`）。
3. 已完成：识别窗口的「翻译」按钮、译文区、源语言选择、「复制译文」，以及设置里的「本地翻译」开关。
4. 已完成：xtask 固定模型和源码、编译引擎和打包（dmg 和 NSIS）。
5. 签名构建，在 Mac 和 Windows 真机上验收。

## 验证

- 单元测试：合并断行、判断语言、保护片段、标点后处理，以及取消或重新翻译后旧结果会被丢弃。
- 引擎冒烟测试：用固定模型翻译固定的英文和日文句子，检查结果不为空，并记录从启动进程到退出的端到端耗时。
- `cargo xtask prepare --offline` 用缓存通过，SHA 不匹配时中止；用 `otool -L` 检查 macOS 产物的依赖，用 `dumpbin /dependents` 检查 Windows 产物的依赖。
- `./scripts/check.sh --quick native`。
- 在 macOS 上用固定的 `KIRI_SIGNING_IDENTITY` 签名构建，安装到独立路径后验收；在 Windows 实机上安装 NSIS 包验收。两个平台都要实际截取英文、日文和中英混排的截图，并记录首次翻译和之后翻译的耗时。
- 资源回收：每次翻译完成、取消或强制结束 Kiri 后，都没有残留的 `kiri-translate` 进程；连续翻译 50 次后，主进程常驻内存没有增长。
