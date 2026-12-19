export interface Identity {
  compiler: string;
  version: string;
  commit?: string;
}

export interface Diagnostic {
  file: string;
  line: number;
  column: number;
  severity: "error" | "warning";
  message: string;
  /** iecf's diagnostics carry more: code, start, end, end_line, end_column */
  [more: string]: unknown;
}

export interface Manifest {
  checkers: Record<string, { file: string; size: number; sha256: string; identity: Identity }>;
}

export type CheckerName = "iecf" | "micropython" | "c" | "cpp";

export interface Checker {
  identity: Identity | null;
  check(files: Record<string, string>, options?: unknown): Diagnostic[];
}

export function loadChecker(
  manifest: Manifest,
  name: CheckerName,
  how?: { base?: string; server?: Identity }
): Promise<Checker | null>;

export function cachedResponse(name: string, url: string): Promise<Response>;
export function identityOf(module: WebAssembly.Module): Identity | null;
export function sameCompiler(a: Identity | null, b: Identity | null): boolean;
export function runWasi(
  module: WebAssembly.Module,
  args: string[],
  files: Record<string, string | Uint8Array>
): { code: number; stdout: string; stderr: string; out: Record<string, Uint8Array> };
export function checkMicroPython(module: WebAssembly.Module, text: string, name?: string): Diagnostic[];
export function checkC(
  module: WebAssembly.Module,
  files: Record<string, string>,
  how?: { main?: string; options?: string[] }
): Diagnostic[];
export function checkCpp(
  module: WebAssembly.Module,
  files: Record<string, string>,
  how?: { main?: string; options?: string[] }
): Diagnostic[];
export function loadIecf(source: WebAssembly.Module | Response | BufferSource | Promise<unknown>): Promise<{
  version: string;
  check(files: { name: string; text: string }[], options?: { extensions?: string[] }): Diagnostic[];
}>;
