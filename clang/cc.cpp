// `zig cc` for the browser: the clang and wasm-ld inside the build's zig
// (the zig in pins.json), built to WebAssembly, doing what zig does for the
// calls wasmplc-build makes. Each call is matched to one of zig's own
// commands (cc.inc, from `zig cc -###` by gen-cc.mjs), its files and its
// -isystem/-D/-I options put in that command's slots, then run here: a
// compile is clang's cc1 in this process, a link is lld's wasm driver.
//
//   cc <the options wasmplc-build gives zig cc>
//   cc c++ <options>   as `zig c++` (a C++ profile)
//
// zig's headers are read at /zig/lib and its C runtime at /zig/rt, from the
// file system the host gives (WASI). Diagnostics go to stderr as clang
// writes them; the exit code is clang's or wasm-ld's (1 on an error), 2 for a
// call no profile has.
#include "clang/Basic/Diagnostic.h"
#include "clang/Basic/DiagnosticOptions.h"
#include "clang/CodeGen/CodeGenAction.h"
#include "clang/Frontend/CompilerInstance.h"
#include "clang/Frontend/CompilerInvocation.h"
#include "clang/Frontend/FrontendActions.h"
#include "clang/Frontend/TextDiagnosticBuffer.h"
#include "lld/Common/Driver.h"
#include "llvm/Support/CommandLine.h"
#include "llvm/Support/TargetSelect.h"
#include "llvm/Support/raw_ostream.h"

#include <cstdio>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

LLD_HAS_DRIVER(wasm)

using namespace clang;

namespace {

struct Profile {
  const char *key; // the zig cc options, without the call's own
  bool link;
  const char *const *cmd;
  int size;
};
#include "cc.inc"

bool starts(const char *s, const char *prefix) { return std::strncmp(s, prefix, std::strlen(prefix)) == 0; }

std::string baseName(const std::string &path) {
  auto slash = path.rfind('/');
  return slash == std::string::npos ? path : path.substr(slash + 1);
}

int compile(const std::vector<std::string> &cmd) {
  std::vector<const char *> args;
  for (const auto &a : cmd)
    args.push_back(a.c_str());

  DiagnosticOptions argOpts;
  auto *argDiags = new TextDiagnosticBuffer;
  DiagnosticsEngine diags(DiagnosticIDs::create(), argOpts, argDiags);
  auto invocation = std::make_shared<CompilerInvocation>();
  bool ok = CompilerInvocation::CreateFromArgs(*invocation, args, diags, "cc");

  CompilerInstance clang(std::move(invocation));
  clang.createVirtualFileSystem();
  clang.createDiagnostics();
  argDiags->FlushDiagnostics(clang.getDiagnostics());
  if (!ok) {
    clang.getDiagnosticClient().finish();
    return 1;
  }
  // -mllvm options are the code generator's (-wasm-enable-sjlj): clang's
  // own driver hands them over before the action, as here.
  const auto &llvmArgs = clang.getFrontendOpts().LLVMArgs;
  if (!llvmArgs.empty()) {
    std::vector<const char *> argv = {"cc"};
    for (const auto &a : llvmArgs)
      argv.push_back(a.c_str());
    llvm::cl::ParseCommandLineOptions(argv.size(), argv.data());
  }
  std::unique_ptr<FrontendAction> action;
  switch (clang.getFrontendOpts().ProgramAction) {
  case frontend::EmitObj:
    action = std::make_unique<EmitObjAction>();
    break;
  case frontend::ParseSyntaxOnly:
    action = std::make_unique<SyntaxOnlyAction>();
    break;
  default:
    std::fputs("cc: zig's command is neither a compile nor a check\n", stderr);
    return 2;
  }
  ok = clang.ExecuteAction(*action);
  clang.getDiagnosticClient().finish();
  llvm::errs().flush();
  return ok && !clang.getDiagnostics().hasErrorOccurred() ? 0 : 1;
}

int link(const std::vector<std::string> &cmd) {
  std::vector<const char *> args;
  for (const auto &a : cmd)
    args.push_back(a.c_str());
  bool ok = lld::wasm::link(args, llvm::outs(), llvm::errs(), /*exitEarly=*/false, /*disableOutput=*/false);
  llvm::outs().flush();
  llvm::errs().flush();
  return ok ? 0 : 1;
}

} // namespace

int main(int argc, char **argv) {
  // The call: its own files and options apart, the rest its profile's key.
  std::vector<std::string> sys, di, inputs, rest;
  std::string out;
  for (int i = 1; i < argc; i++) {
    const char *a = argv[i];
    auto value = [&](const char *flag) -> const char * {
      size_t n = std::strlen(flag);
      if (a[n])
        return a + n;
      return i + 1 < argc ? argv[++i] : nullptr;
    };
    const char *v = nullptr;
    if (i == 1 && !std::strcmp(a, "c++")) {
      rest.push_back(a); // `zig c++`: a C++ profile's key starts so
    } else if (!std::strcmp(a, "-o")) {
      if (i + 1 < argc)
        out = argv[++i];
    } else if (starts(a, "-isystem")) {
      if ((v = value("-isystem")))
        sys.push_back(v);
    } else if (starts(a, "-I") || starts(a, "-D") || starts(a, "-U")) {
      char flag[3] = {a[0], a[1], 0};
      if ((v = value(flag))) {
        di.push_back(flag);
        di.push_back(v);
      }
    } else if (a[0] != '-') {
      inputs.push_back(a);
    } else {
      rest.push_back(a);
    }
  }
  std::string key;
  for (const auto &r : rest)
    key += (key.empty() ? "" : " ") + r;

  const Profile *profile = nullptr;
  for (const Profile &p : profiles)
    if (key == p.key)
      profile = &p;
  if (!profile || out.empty() || inputs.empty() || (!profile->link && inputs.size() != 1)) {
    std::fprintf(stderr, "cc: no zig command for `zig cc %s` (%zu input(s)%s)\n", key.c_str(), inputs.size(),
                 out.empty() ? ", no -o" : "");
    return 2;
  }

  std::vector<std::string> cmd;
  for (int i = 0; i < profile->size; i++) {
    std::string a = profile->cmd[i];
    if (a == "@SYS@") {
      for (const auto &s : sys)
        cmd.insert(cmd.end(), {"-isystem", s});
    } else if (a == "@DI@") {
      cmd.insert(cmd.end(), di.begin(), di.end());
    } else if (a == "@IN@") {
      cmd.push_back(inputs[0]);
    } else if (a == "@MAIN@") {
      cmd.push_back(baseName(inputs[0]));
    } else if (a == "@OUT@") {
      cmd.push_back(out);
    } else if (a == "@OBJS@") {
      cmd.insert(cmd.end(), inputs.begin(), inputs.end());
    } else if (a.size() > 5 && a.compare(a.size() - 5, 5, "@CWD@") == 0) {
      cmd.push_back(a.substr(0, a.size() - 5) + "/");
    } else {
      cmd.push_back(a);
    }
  }

  if (profile->link)
    return link(cmd);
  LLVMInitializeWebAssemblyTargetInfo();
  LLVMInitializeWebAssemblyTarget();
  LLVMInitializeWebAssemblyTargetMC();
  LLVMInitializeWebAssemblyAsmPrinter();
  LLVMInitializeWebAssemblyAsmParser();
  return compile(cmd);
}
