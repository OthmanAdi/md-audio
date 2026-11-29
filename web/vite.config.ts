import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { readFileSync } from "node:fs";
export default defineConfig({
  base: "/md-audio/",
  plugins: [react(), {
    name: "project-license",
    generateBundle() {
      this.emitFile({type:"asset",fileName:"LICENSE.txt",source:readFileSync(new URL("../LICENSE",import.meta.url),"utf8")});
      // Worker and CSS-only dependencies aren't listed in Vite's main JS bundle report.
      for (const pkg of ["kokoro-js", "@huggingface/transformers", "phonemizer",
        "@fontsource/ibm-plex-mono", "@fontsource-variable/space-grotesk"]) {
        this.emitFile({
          type: "asset", fileName: "licenses/" + pkg.replaceAll("/", "-") + ".txt",
          source: readFileSync(new URL("./node_modules/" + pkg + "/LICENSE", import.meta.url), "utf8"),
        });
      }
    },
  }],
  worker: { format: "es" },
  optimizeDeps: { exclude: ["kokoro-js"] },
  build: { target: "es2022", license: {fileName:"third-party-licenses.md"} },
});
