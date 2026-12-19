// Which compiler a checker is: `{compiler, version, commit?}`, in its
// `checker.identity` custom section, readable from the compiled module
// before it is run. sameCompiler compares it with another toolchain's
// identity in the same form.

const SECTION = "checker.identity";

/** @param {WebAssembly.Module} module */
export function identityOf(module) {
  const [section] = WebAssembly.Module.customSections(module, SECTION);
  if (!section) return null;
  return JSON.parse(new TextDecoder().decode(section));
}

/**
 * The rule: the same compiler, the same version, and the same commit when
 * both sides know theirs; a short hash matches the full one.
 */
export function sameCompiler(a, b) {
  if (!a || !b || a.compiler !== b.compiler || a.version !== b.version) return false;
  if (!a.commit || !b.commit) return true;
  return a.commit.startsWith(b.commit) || b.commit.startsWith(a.commit);
}
