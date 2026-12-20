// C++'s checker: clang's front end, the clang inside the build's zig (the
// zig in pins.json), parsing and type-checking one file with the options
// zig's clang gets for wasm32-wasi C++ (cc1.inc, from `zig c++ -###`), no
// code generator. Diagnostics go to stderr as
// `file:line:column: error: message`; exit 0 when there is no error, 1
// otherwise, 2 for a wrong call.
//
//   check [-D/-I/-std options] file.cpp
//   check --make-pch out.pch [options] header.h   precompiles a header
//
// The second form is for a program's leading #include <...> lines: kept,
// precompiled, between checks (js/src/cpp.js), a check passes the result
// with -include-pch and parses no standard header again.
//
// The standard headers it carries (headers.txt) are built in
// and served from memory under /zig/lib, where zig keeps them, so the
// checker needs no files besides the program's own.
#include "clang/Basic/Diagnostic.h"
#include "clang/Basic/DiagnosticOptions.h"
#include "clang/Frontend/CompilerInstance.h"
#include "clang/Frontend/CompilerInvocation.h"
#include "clang/Frontend/FrontendActions.h"
#include "clang/Frontend/TextDiagnosticBuffer.h"
#include "clang/Frontend/TextDiagnosticPrinter.h"
#include "llvm/Support/MemoryBuffer.h"
#include "llvm/Support/VirtualFileSystem.h"
#include "llvm/Support/raw_ostream.h"

#include <cstdio>
#include <cstring>
#include <memory>
#include <vector>

using namespace clang;

namespace {

// zig's cc1 options for wasm32-wasi C++, paths under /zig/lib.
const char *const cc1[] = {
#include "cc1.inc"
};

// The built-in headers: a table of {path, offset, size} into one blob, each
// header followed by the NUL the lexer stops at.
struct Header {
  const char *path;
  unsigned offset, size;
};
const Header headers[] = {
#include "headers.inc"
};
const char blob[] = {
#embed "headers.bin"
};

} // namespace

int main(int argc, char **argv) {
  if (argc < 2) {
    std::fputs("usage: check [options] file.cpp\n", stderr);
    return 2;
  }
  bool pch = std::strcmp(argv[1], "--make-pch") == 0;
  if (pch && argc < 4) {
    std::fputs("usage: check --make-pch out.pch [options] header.h\n", stderr);
    return 2;
  }
  std::vector<const char *> args(std::begin(cc1), std::end(cc1));
  if (pch)
    args.insert(args.end(), {"-emit-pch", "-o", argv[2], "-fno-caret-diagnostics"});
  else
    args.insert(args.end(), {"-fsyntax-only", "-fno-caret-diagnostics"});
  for (int i = pch ? 3 : 1; i < argc - 1; i++)
    args.push_back(argv[i]);
  args.insert(args.end(), {"-x", pch ? "c++-header" : "c++", argv[argc - 1]});

  // The program's files from the real file system (WASI), the headers from
  // memory over it.
  auto memory = llvm::makeIntrusiveRefCnt<llvm::vfs::InMemoryFileSystem>();
  for (const Header &h : headers)
    memory->addFile(h.path, 0, llvm::MemoryBuffer::getMemBuffer(llvm::StringRef(blob + h.offset, h.size), h.path));
  auto files = llvm::makeIntrusiveRefCnt<llvm::vfs::OverlayFileSystem>(llvm::vfs::getRealFileSystem());
  files->pushOverlay(memory);

  DiagnosticOptions argOpts;
  auto *argDiags = new TextDiagnosticBuffer;
  DiagnosticsEngine diags(DiagnosticIDs::create(), argOpts, argDiags);
  auto invocation = std::make_shared<CompilerInvocation>();
  bool ok = CompilerInvocation::CreateFromArgs(*invocation, args, diags, argv[0]);

  CompilerInstance clang(std::move(invocation));
  clang.createVirtualFileSystem(files, argDiags);
  clang.createDiagnostics();
  argDiags->FlushDiagnostics(clang.getDiagnostics());
  if (!ok) {
    clang.getDiagnosticClient().finish();
    return 2;
  }
  if (pch) {
    GeneratePCHAction action;
    ok = clang.ExecuteAction(action);
  } else {
    SyntaxOnlyAction action;
    ok = clang.ExecuteAction(action);
  }
  clang.getDiagnosticClient().finish();
  llvm::errs().flush();
  return ok && !clang.getDiagnostics().hasErrorOccurred() ? 0 : 1;
}
