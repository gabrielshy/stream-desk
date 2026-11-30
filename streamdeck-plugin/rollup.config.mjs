import commonjs from "@rollup/plugin-commonjs";
import nodeResolve from "@rollup/plugin-node-resolve";
import terser from "@rollup/plugin-terser";
import typescript from "@rollup/plugin-typescript";

const watching = Boolean(process.env.ROLLUP_WATCH);
const out = "com.streamdesk.deck.sdPlugin/bin/plugin.js";

/** @type {import('rollup').RollupOptions} */
export default {
	input: "src/plugin.ts",
	output: {
		file: out,
		format: "esm",
		sourcemap: watching,
	},
	// ws is bundled; its optional native add-ons are not installed and not needed.
	external: ["bufferutil", "utf-8-validate"],
	plugins: [
		typescript({ tsconfig: "./tsconfig.json", noEmit: false, outDir: "com.streamdesk.deck.sdPlugin/bin", declaration: false, include: ["src/**/*.ts"] }),
		nodeResolve({ browser: false, exportConditions: ["node"], preferBuiltins: true }),
		commonjs(),
		!watching && terser(),
		{
			name: "emit-package-json",
			generateBundle() {
				// The plugin folder is treated as an ES module by Node.
				this.emitFile({ type: "asset", fileName: "package.json", source: JSON.stringify({ type: "module" }, null, 2) });
			},
		},
	],
};
