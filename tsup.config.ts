import { defineConfig } from "tsup";

export default defineConfig({
  entry: ["src/bin.ts"],
  format: ["esm"],
  target: "node22",
  outDir: "dist",
  clean: true,
  sourcemap: true,
  minify: false,
  // Runtime packages are devDependencies for the development oracle only;
  // keep them external so the built CLI resolves them from node_modules.
  external: ["@clack/prompts", "chalk", "commander", "figlet", "gradient-string", "yaml", "zod"],
});
