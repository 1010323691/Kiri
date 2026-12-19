// Feasibility benchmark (usage: kiri-bench MODEL_ROOT; env ONLY_EN, ONLY_JA, NOSL, HOLD, VERBOSE): model load time and translation latency for
// en->zh and ja->(en)->zh using bergamot's BlockingService.
#include <chrono>
#include <cstdlib>
#include <thread>
#if defined(__APPLE__)
#include <mach/mach.h>
// Physical footprint in MB, as Activity Monitor reports it.
static long mb() {
  task_vm_info_data_t i;
  mach_msg_type_number_t c = TASK_VM_INFO_COUNT;
  task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&i, &c);
  return (long)(i.phys_footprint >> 20);
}
#elif defined(_WIN32)
#define NOMINMAX
#include <windows.h>
#include <psapi.h>
// Private working set in MB.
static long mb() {
  PROCESS_MEMORY_COUNTERS_EX c{};
  GetProcessMemoryInfo(GetCurrentProcess(), (PROCESS_MEMORY_COUNTERS *)&c, sizeof(c));
  return (long)(c.PrivateUsage >> 20);
}
#else
static long mb() { return -1; }
#endif
#include <iostream>
#include <string>
#include <vector>

#include "translator/parser.h"
#include "translator/response.h"
#include "translator/response_options.h"
#include "translator/service.h"

using marian::bergamot::BlockingService;
using marian::bergamot::ResponseOptions;
using marian::bergamot::TranslationModel;
using marian::bergamot::parseOptionsFromString;
using Clock = std::chrono::steady_clock;

static double ms(Clock::time_point a, Clock::time_point b) {
  return std::chrono::duration<double, std::milli>(b - a).count();
}

static std::string config(const std::string &dir, const std::string &pair, bool split) {
  std::string vocabs = split ? "  - " + dir + "/srcvocab." + pair + ".spm\n  - " + dir + "/trgvocab." + pair + ".spm\n"
                             : "  - " + dir + "/vocab." + pair + ".spm\n  - " + dir + "/vocab." + pair + ".spm\n";
  return "models:\n  - " + dir + "/model." + pair + ".intgemm.alphas.bin\n" + "vocabs:\n" + vocabs +
         (getenv("NOSL") ? std::string("") : "shortlist:\n  - " + dir + "/lex.50.50." + pair + ".s2t.bin\n  - false\n") +
         "beam-size: 1\nnormalize: 1.0\nword-penalty: 0\nmax-length-break: 128\nmini-batch-words: 1024\n"
         "workspace: " + std::string(getenv("WS") ? getenv("WS") : "128") + "\nmax-length-factor: 2.0\nskip-cost: true\ncpu-threads: 0\nquiet: " + std::string(getenv("VERBOSE") ? "false" : "true") + "\n"
         "quiet-translation: true\ngemm-precision: int8shiftAlphaAll\nalignment: soft\nssplit-mode: paragraph\n";
}

static std::shared_ptr<TranslationModel> load(const std::string &cfg, const char *name) {
  auto t0 = Clock::now();
  auto options = parseOptionsFromString(cfg, /*validate=*/false);
  auto model = std::make_shared<TranslationModel>(options);
  std::cout << "load " << name << ": " << ms(t0, Clock::now()) << " ms, footprint " << mb() << " MB\n";
  return model;
}

static void run(BlockingService &svc, std::shared_ptr<TranslationModel> a, std::shared_ptr<TranslationModel> b,
                const std::vector<std::string> &input, const char *label, int repeats) {
  for (int r = 0; r < repeats; ++r) {
    std::vector<std::string> src = input;
    std::vector<ResponseOptions> opts(src.size());
    auto t0 = Clock::now();
    auto out = b ? svc.pivotMultiple(a, b, std::move(src), opts) : svc.translateMultiple(a, std::move(src), opts);
    double t = ms(t0, Clock::now());
    std::cout << label << " run " << r + 1 << ": " << t << " ms, footprint " << mb() << " MB\n";
    if (r == 0)
      for (size_t i = 0; i < out.size(); ++i)
        std::cout << "  [" << i << "] " << input[i] << "\n   => " << out[i].target.text << "\n";
  }
}

int main(int argc, char **argv) {
  std::cout << std::unitbuf;  // keep output when the process aborts
  std::string root = argc > 1 ? argv[1] : "models";
  std::cout << "start footprint " << mb() << " MB\n";
  BlockingService::Config sc;
  sc.cacheSize = 0;
  BlockingService svc(sc);

  auto enzh = load(config(root + "/en-zh", "enzh", true), "en-zh");
  if (getenv("ONLY_EN")) { run(svc, enzh, nullptr, {"Press Enter to copy the selection to the clipboard, or Esc to cancel."}, "en only", 3); if (getenv("HOLD")) { std::cout << "holding" << std::endl; std::this_thread::sleep_for(std::chrono::seconds(4)); } return 0; }
  auto jaen = load(config(root + "/ja-en", "jaen", false), "ja-en");

  std::vector<std::string> en = {
      "Screen Recording is off. Enable Kiri in System Settings, then quit and reopen it once.",
      "Press Enter to copy the selection to the clipboard, or Esc to cancel.",
      "The quick brown fox jumps over the lazy dog.",
  };
  std::vector<std::string> ja = {
      "画面収録がオフになっています。システム設定でKiriを有効にしてから、一度終了して再度開いてください。",
      "選択範囲をクリップボードにコピーするにはEnterキーを、キャンセルするにはEscキーを押してください。",
      "本日の会議は午後三時から第二会議室で行います。",
  };
  if (getenv("ONLY_JA")) { run(svc, jaen, enzh, ja, "ja only", 1); return 0; }
  std::string longEn;
  for (int i = 0; i < 20; ++i) longEn += en[i % 3] + " ";

  run(svc, enzh, nullptr, en, "en->zh x3", 5);
  run(svc, jaen, enzh, ja, "ja->en->zh x3", 5);
  run(svc, enzh, nullptr, {longEn}, "en->zh long(~1500 chars)", 3);
  if (getenv("HOLD")) { std::cout << "holding" << std::endl; std::this_thread::sleep_for(std::chrono::seconds(4)); }
  return 0;
}
