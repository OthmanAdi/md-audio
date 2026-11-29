import test from "node:test";
import assert from "node:assert/strict";
import { parseMarkdown } from "../src/markdown.ts";
test("speaks visible Markdown and skips metadata, markup and fenced code", () => {
  const plan = parseMarkdown("\ufeff---\r\ntitle: private\r\n---\r\n# Heading\n\nVisit [the garden](https://example.org).\n\n- Read `notes.md`\n- Then **stop**\n\n```js\nignored()\n```\n\n![plot](image.png)");
  assert.equal(plan.title,"Heading");
  assert.equal(plan.text,"Heading\n\nVisit the garden.\n\nRead notes.md\n\nThen stop");
});
test("empty and code-only files have no chunks",()=>assert.deepEqual(parseMarkdown("    code only").chunks,[]));
test("long paragraphs preserve words and bounded speech chunks",()=>{
  const input=("Take one step. Then pause! ").repeat(90).trim();
  const chunks=parseMarkdown(input).chunks;
  assert.equal(chunks.join(" "),input);
  assert.ok(chunks.every(c=>c.length<=200));
});
