// Node 24 原生 TypeScript 类型擦除 + 扩展名补全加载钩子：
// 让仓库内 `./ipc`、`../types/api` 等无扩展名相对导入无需 tsx/vitest 即可直接运行 `node --test`。

import { registerHooks } from "node:module";
import { statSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith(".") && context.parentURL && context.parentURL.startsWith("file:")) {
      const base = path.resolve(path.dirname(fileURLToPath(context.parentURL)), specifier);
      const candidates = [base, `${base}.ts`, `${base}.mjs`, path.join(base, "index.ts")];
      for (const candidate of candidates) {
        if (!candidate.endsWith(".vue") && statSync(candidate, { throwIfNoEntry: false })?.isFile()) {
          return { url: pathToFileURL(candidate).href, shortCircuit: true };
        }
      }
    }
    return nextResolve(specifier, context);
  },
});

export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
