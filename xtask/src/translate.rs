//! Local translation: the kiri-translate engine, built from a pinned
//! Mozilla Translations commit, and its pinned Firefox models.
use super::*;
use std::path::PathBuf;

const REPOSITORY: &str = "https://github.com/mozilla/translations.git";
const COMMIT: &str = "69c16b73f5e907466799d79e14b8df2241479c41";
/// Submodules the engine needs. Git checks each against the commit that
/// the pinned superproject records.
const SUBMODULES: &[&str] = &[
    "inference/3rd_party/ssplit-cpp",
    "inference/marian-fork/src/3rd_party/sentencepiece",
    "inference/marian-fork/src/3rd_party/intgemm",
    "inference/marian-fork/src/3rd_party/ruy",
    "inference/marian-fork/src/3rd_party/simd_utils",
];
const RUY_CPUINFO: &str = "5916273f79a21551890fd3d56fc5375a78d1598d";
const PATCH: &str = "translate/patches/0001-macos-windows-build-fixes.patch";
const PCRE2: (&str, &str) = (
    "https://github.com/PhilipHazel/pcre2/releases/download/pcre2-10.39/pcre2-10.39.tar.gz",
    "0781bd2536ef5279b1943471fdcdbd9961a2845e1d2c9ad849b9bd98ba1a9bd4",
);
const MODEL_BASE: &str =
    "https://storage.googleapis.com/moz-fx-translations-data--303e-prod-translations-data/models/";
/// Installed name, registry path (gzip) and SHA-256 of the decompressed file.
pub(super) const MODELS: &[(&str, &str, &str)] = &[
    (
        "en-zh/model.bin",
        "en-zh/llmaat_finetune10M_qe8_f2_ByQcSxGXQRqGi-UTxYE43g/exported/model.enzh.intgemm.alphas.bin.gz",
        "4e5accc141373565ddc8fa1565bceaa8d0c3482a82cab8131c719ebcc6c2157c",
    ),
    (
        "en-zh/lex.bin",
        "en-zh/llmaat_finetune10M_qe8_f2_ByQcSxGXQRqGi-UTxYE43g/exported/lex.50.50.enzh.s2t.bin.gz",
        "8575d8daa10e2dbff316dcdf8e1ce475357bcc2c92bdc63b736a2d5add22f681",
    ),
    (
        "en-zh/srcvocab.spm",
        "en-zh/llmaat_finetune10M_qe8_f2_ByQcSxGXQRqGi-UTxYE43g/exported/srcvocab.enzh.spm.gz",
        "bd9b65504acc6d9726dd281f7defc2adb7c2c22d0688fe2f84697de25197c8c5",
    ),
    (
        "en-zh/trgvocab.spm",
        "en-zh/llmaat_finetune10M_qe8_f2_ByQcSxGXQRqGi-UTxYE43g/exported/trgvocab.enzh.spm.gz",
        "aded6993c36e440284d11cec3f6b8aef9c0e43188a772d80be342a713adf223d",
    ),
    (
        "ja-en/model.bin",
        "ja-en/cjk_icu_base_U4VUAW3STh-bF0Sr-dX69g/exported/model.jaen.intgemm.alphas.bin.gz",
        "a9bf800679bba570520e1161d7b4fbfcb957add32ca35812134add85689752ad",
    ),
    (
        "ja-en/lex.bin",
        "ja-en/cjk_icu_base_U4VUAW3STh-bF0Sr-dX69g/exported/lex.50.50.jaen.s2t.bin.gz",
        "8f858a72fcbaa476c582577b04d6f5f89d645d2335b0b4a794c2706d4b1f75ff",
    ),
    (
        "ja-en/vocab.spm",
        "ja-en/cjk_icu_base_U4VUAW3STh-bF0Sr-dX69g/exported/vocab.jaen.spm.gz",
        "5cb217758bae05877bb3f0c2f612e4e7c1e4cb03c10db11f4a47098d7ae62919",
    ),
];

/// Engine name in an installed app.
pub(super) fn engine_name(target: &str) -> &'static str {
    if target.contains("windows") {
        "kiri-translate.exe"
    } else {
        "kiri-translate"
    }
}

/// `target/translate-runtime/TARGET`: the engine, `models/translate/…`,
/// `translate-NOTICE.txt` and `translate-LICENSE`.
pub fn run(target: &str, offline: bool) -> Result<PathBuf> {
    let out = Path::new("target/translate-runtime").join(target);
    for &(name, remote, digest) in MODELS {
        let dest = out.join("models/translate").join(name);
        let hint = || format!("run `cargo xtask translate {target}` once with network access");
        prepare::install(&dest, Path::new(""), digest, offline, |path| {
            let gz = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            prepare::download(&format!("{MODEL_BASE}{remote}"), gz.path())?;
            let mut reader = flate2::read::GzDecoder::new(fs::File::open(gz.path())?);
            std::io::copy(&mut reader, &mut fs::File::create(path)?)?;
            Ok(())
        })
        .with_context(hint)?;
    }
    let src = source(target, offline)?;
    let built = build(target, &src)?;
    let engine = out.join(engine_name(target));
    fs::copy(&built, &engine)?;
    fs::copy("translate/NOTICE.txt", out.join("translate-NOTICE.txt"))?;
    fs::copy(src.join("LICENSE"), out.join("translate-LICENSE"))?;
    println!("Verified {} translation models and built {}", MODELS.len(), engine.display());
    Ok(out)
}

fn git(dir: &Path, args: &[&str]) -> Result<()> {
    ensure!(
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .context("git is required to fetch the translation engine")?
            .success(),
        "git {} failed",
        args.join(" ")
    );
    Ok(())
}

/// A patched checkout of the pinned engine source, reused while the commit
/// and the patch stay the same.
fn source(target: &str, offline: bool) -> Result<PathBuf> {
    let work = Path::new("target/translate-engine").join(target);
    let src = work.join("src");
    // Not canonicalize: on Windows it returns \\?\ paths CMake and git reject.
    let main = std::path::absolute("translate/main.cpp")?;
    let stamp = format!(
        "{COMMIT} {:x} {}\n",
        Sha256::digest(fs::read(PATCH)?),
        main.display()
    );
    let ready = work.join("source.stamp");
    if fs::read_to_string(&ready).ok().as_deref() == Some(stamp.as_str()) {
        return Ok(src);
    }
    ensure!(
        !offline,
        "translation engine source is not cached; run `cargo xtask translate {target}` once with network access"
    );
    let _ = fs::remove_file(&ready);
    if src.exists() {
        fs::remove_dir_all(&src)?; // only ever our own cache
    }
    fs::create_dir_all(&src)?;
    git(&src, &["init", "-q"])?;
    git(&src, &["remote", "add", "origin", REPOSITORY])?;
    git(&src, &["sparse-checkout", "set", "--cone", "inference"])?;
    git(&src, &["fetch", "-q", "--depth", "1", "--filter=blob:none", "origin", COMMIT])?;
    git(&src, &["checkout", "-q", "FETCH_HEAD"])?;
    let head = Command::new("git").arg("-C").arg(&src).args(["rev-parse", "HEAD"]).output()?;
    ensure!(String::from_utf8_lossy(&head.stdout).trim() == COMMIT, "unexpected engine commit");
    let mut args = vec!["submodule", "update", "--init", "--depth", "1", "-q", "--"];
    args.extend(SUBMODULES);
    git(&src, &args)?;
    let ruy = src.join("inference/marian-fork/src/3rd_party/ruy");
    git(&ruy, &["submodule", "update", "--init", "--depth", "1", "-q", "--", "third_party/cpuinfo"])?;
    let cpuinfo = Command::new("git")
        .arg("-C")
        .arg(ruy.join("third_party/cpuinfo"))
        .args(["rev-parse", "HEAD"])
        .output()?;
    ensure!(String::from_utf8_lossy(&cpuinfo.stdout).trim() == RUY_CPUINFO, "unexpected cpuinfo commit");
    let patch = std::path::absolute(PATCH)?;
    git(&src, &["apply", "--unsafe-paths", &patch.to_string_lossy()])?;
    // Build kiri-translate as one more bergamot app.
    let app = src.join("inference/src/app/CMakeLists.txt");
    let mut cmake = fs::read_to_string(&app)?;
    cmake += &format!(
        "\nadd_executable(kiri-translate \"{}\")\ntarget_link_libraries(kiri-translate PRIVATE bergamot-translator-source)\n",
        main.to_string_lossy().replace('\\', "/")
    );
    fs::write(&app, cmake)?;
    // ssplit downloads PCRE2 unless its source is present; give it a verified copy.
    let archive = work.join("pcre2-10.39.tar.gz");
    prepare::install(&archive, Path::new(""), PCRE2.1, false, |p| prepare::download(PCRE2.0, p))?;
    let third = src.join("inference/3rd_party/ssplit-cpp/src/3rd-party");
    fs::create_dir_all(&third)?;
    ensure!(
        Command::new("tar").arg("-xzf").arg(&archive).arg("-C").arg(&third).status()?.success(),
        "PCRE2 extraction failed"
    );
    ensure!(third.join("pcre2-10.39/configure").is_file(), "PCRE2 source incomplete");
    let _ = fs::remove_dir_all(work.join("build"));
    fs::write(&ready, stamp)?;
    Ok(src)
}

/// Configure flags. Each one is needed: see docs/translation-plan.md.
fn flags(target: &str) -> Result<Vec<String>> {
    let mut f: Vec<String> = [
        "-DCMAKE_BUILD_TYPE=Release",
        "-DCOMPILE_TESTS=OFF",
        "-DSSPLIT_USE_INTERNAL_PCRE2=ON",
        "-DCMAKE_POLICY_VERSION_MINIMUM=3.5",
        "-DCMAKE_POLICY_DEFAULT_CMP0091=NEW",
    ]
    .map(String::from)
    .into();
    match target {
        "aarch64-apple-darwin" | "x86_64-apple-darwin" => {
            let arm = target.starts_with("aarch64");
            ensure!(
                arm == cfg!(target_arch = "aarch64"),
                "build the {target} translation engine on a {target} host"
            );
            // Marian's TargetArch rejects CMAKE_OSX_ARCHITECTURES=arm64, so
            // build for the host architecture only.
            f.push("-DCMAKE_OSX_DEPLOYMENT_TARGET=14.0".into());
            // Never -march=native: the engine must run on every supported CPU.
            f.push(format!("-DBUILD_ARCH={}", if arm { "armv8-a" } else { "x86-64-v2" }));
        }
        "x86_64-pc-windows-msvc" => {
            f.extend(
                [
                    "-G",
                    "Ninja",
                    "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded",
                    "-DBUILD_ARCH=x86-64-v2",
                    // Without a float BLAS the first translation aborts.
                    "-DUSE_RUY=ON",
                    "-DUSE_RUY_SGEMM=ON",
                ]
                .map(String::from),
            );
        }
        _ => bail!("local translation does not support {target} yet"),
    }
    Ok(f)
}

/// Outside a developer prompt, run cmake inside the newest Visual Studio's.
#[cfg(windows)]
fn developer_cmake(args: &[String]) -> Result<Option<Command>> {
    use std::os::windows::process::CommandExt;
    if Command::new("where").arg("cl.exe").output()?.status.success() {
        return Ok(None);
    }
    let vswhere = Path::new(&std::env::var("ProgramFiles(x86)")?)
        .join("Microsoft Visual Studio/Installer/vswhere.exe");
    let found = Command::new(vswhere)
        .args(["-latest", "-products", "*", "-property", "installationPath"])
        .output()
        .context("Visual Studio Build Tools are required")?;
    let vs = String::from_utf8_lossy(&found.stdout).trim().to_owned();
    ensure!(!vs.is_empty(), "Visual Studio Build Tools are required");
    let line = args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(" ");
    let mut c = Command::new("cmd");
    // cmd.exe does not understand the \" escapes Command::arg would add.
    c.raw_arg(format!(
        "/S /C \"call \"{vs}\\VC\\Auxiliary\\Build\\vcvars64.bat\" >nul && cmake {line}\""
    ));
    Ok(Some(c))
}

fn cmake(args: &[String]) -> Result<()> {
    let plain = || {
        let mut c = Command::new("cmake");
        c.args(args);
        c
    };
    #[cfg(windows)]
    let mut command = developer_cmake(args)?.unwrap_or_else(plain);
    #[cfg(not(windows))]
    let mut command = plain();
    if cfg!(windows) {
        // Chinese Windows reads sources as GBK; Marian turns warnings into errors.
        command.env("CL", "/utf-8").env("_CL_", "/WX-");
    }
    command.env("CMAKE_POLICY_VERSION_MINIMUM", "3.5");
    ensure!(command.status().context("CMake is required")?.success(), "CMake failed");
    Ok(())
}

fn build(target: &str, src: &Path) -> Result<PathBuf> {
    let build = src.parent().unwrap().join("build");
    let source = src.join("inference");
    let configured = src.parent().unwrap().join("configure.stamp");
    let wanted = flags(target)?.join(" ");
    if fs::read_to_string(&configured).ok().as_deref() != Some(wanted.as_str()) {
        let _ = fs::remove_file(&configured);
        if build.exists() {
            fs::remove_dir_all(&build)?;
        }
        let mut args = vec![
            "-S".to_owned(),
            source.to_string_lossy().into_owned(),
            "-B".to_owned(),
            build.to_string_lossy().into_owned(),
        ];
        args.extend(flags(target)?);
        cmake(&args)?;
        fs::write(&configured, wanted)?;
    }
    let jobs = std::thread::available_parallelism().map_or(4, |n| n.get()).to_string();
    cmake(&[
        "--build".into(),
        build.to_string_lossy().into_owned(),
        "--target".into(),
        "kiri-translate".into(),
        "--config".into(),
        "Release".into(),
        "--parallel".into(),
        jobs,
    ])?;
    let exe = build.join("src/app").join(engine_name(target));
    ensure!(exe.is_file(), "kiri-translate was not built");
    Ok(exe)
}
