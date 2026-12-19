// kiri-translate: one request per process.
//
//   kiri-translate MODELS_DIR en|ja < paragraphs > translations
//
// stdin holds UTF-8 paragraphs, one per line, with "\n" and "\\" escaped.
// stdout holds the Simplified Chinese translations in the same order and
// escaping. The process loads only the models it needs and exits as soon as
// the output is written, so the memory is returned to the system right away.
// Errors go to stderr as one line with a non-zero exit code.
#include <cstdio>
#include <exception>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <iterator>
#include <memory>
#include <sstream>
#include <string>
#include <vector>
#if defined(_WIN32)
#define NOMINMAX
#include <fcntl.h>
#include <io.h>
#include <windows.h>
#include <shellapi.h>
#endif

#include "translator/parser.h"
#include "translator/response.h"
#include "translator/response_options.h"
#include "translator/service.h"

using marian::bergamot::AlignedMemory;
using marian::bergamot::BlockingService;
using marian::bergamot::MemoryBundle;
using marian::bergamot::ResponseOptions;
using marian::bergamot::TranslationModel;
namespace fs = std::filesystem;

namespace {

// Settings shipped by Firefox for these models. Weights, vocabularies and the
// shortlist come from memory, so no path reaches Marian's narrow-string file
// APIs (user names with non-ASCII characters on Windows).
const char *kConfig =
    "beam-size: 1\nnormalize: 1.0\nword-penalty: 0\nmax-length-break: 128\n"
    "mini-batch-words: 1024\nworkspace: 128\nmax-length-factor: 2.0\nskip-cost: true\n"
    "cpu-threads: 0\nquiet: true\nquiet-translation: true\ngemm-precision: int8shiftAlphaAll\n"
    "alignment: soft\nssplit-mode: paragraph\n"
    // Marian still names the embedding layers after the vocabularies.
    "vocabs:\n  - source.spm\n  - target.spm\n";

AlignedMemory read(const fs::path &path, size_t alignment) {
  std::ifstream in(path, std::ios::binary | std::ios::ate);
  if (!in) throw std::runtime_error("missing model file " + path.filename().string());
  auto size = static_cast<size_t>(in.tellg());
  AlignedMemory memory(size, alignment);
  in.seekg(0);
  if (size == 0 || !in.read(memory.begin(), static_cast<std::streamsize>(size)))
    throw std::runtime_error("unreadable model file " + path.filename().string());
  return memory;
}

std::shared_ptr<TranslationModel> load(const fs::path &dir) {
  MemoryBundle bundle;
  bundle.models.push_back(read(dir / "model.bin", 256));
  bundle.shortlist = read(dir / "lex.bin", 64);
  if (fs::exists(dir / "srcvocab.spm")) {
    bundle.vocabs.push_back(std::make_shared<AlignedMemory>(read(dir / "srcvocab.spm", 64)));
    bundle.vocabs.push_back(std::make_shared<AlignedMemory>(read(dir / "trgvocab.spm", 64)));
  } else {
    auto shared = std::make_shared<AlignedMemory>(read(dir / "vocab.spm", 64));
    bundle.vocabs.push_back(shared);
    bundle.vocabs.push_back(shared);
  }
  return std::make_shared<TranslationModel>(std::string(kConfig), std::move(bundle));
}

std::string unescape(const std::string &line) {
  std::string out;
  out.reserve(line.size());
  for (size_t i = 0; i < line.size(); ++i) {
    if (line[i] == '\\' && i + 1 < line.size()) {
      char c = line[++i];
      out += c == 'n' ? '\n' : c;
    } else if (line[i] != '\r') {
      out += line[i];
    }
  }
  return out;
}

std::string escape(const std::string &text) {
  std::string out;
  out.reserve(text.size());
  for (char c : text) {
    if (c == '\\')
      out += "\\\\";
    else if (c == '\n')
      out += "\\n";
    else if (c != '\r')
      out += c;
  }
  return out;
}

int run(int argc, char **argv) {
  if (argc != 3) throw std::runtime_error("usage: kiri-translate MODELS_DIR en|ja");
  const std::string source = argv[2];
  if (source != "en" && source != "ja") throw std::runtime_error("unsupported source language");
#if defined(_WIN32)
  _setmode(_fileno(stdin), _O_BINARY);
  _setmode(_fileno(stdout), _O_BINARY);
  // argv is narrowed through the ANSI code page; read the wide form.
  int count = 0;
  wchar_t **wide = CommandLineToArgvW(GetCommandLineW(), &count);
  if (!wide || count != 3) throw std::runtime_error("unreadable arguments");
  fs::path root(wide[1]);
  LocalFree(wide);
#else
  fs::path root = fs::u8path(argv[1]);
#endif

  std::vector<std::string> input;
  for (std::string line; std::getline(std::cin, line);) input.push_back(unescape(line));
  if (input.empty()) return 0;

  BlockingService::Config config;
  config.logger.level = "off";
  BlockingService service(config);
  auto english = load(root / "en-zh");
  std::vector<ResponseOptions> options(input.size());
  std::vector<marian::bergamot::Response> output;
  if (source == "en") {
    output = service.translateMultiple(english, std::move(input), options);
  } else {
    auto japanese = load(root / "ja-en");
    output = service.pivotMultiple(japanese, english, std::move(input), options);
  }
  std::string text;
  for (auto &response : output) text += escape(response.target.text) + '\n';
  std::fwrite(text.data(), 1, text.size(), stdout);
  return std::fflush(stdout) == 0 ? 0 : 1;
}

}  // namespace

int main(int argc, char **argv) {
  try {
    return run(argc, argv);
  } catch (const std::exception &e) {
    std::fprintf(stderr, "%s\n", e.what());
    return 2;
  }
}
