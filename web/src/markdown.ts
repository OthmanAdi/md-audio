import { Lexer, type Token, type Tokens } from "marked";
import { decodeHTML } from "entities";

export interface Narration {
  title: string;
  text: string;
  chunks: string[];
}

function inline(tokens: Token[]): string {
  return tokens.map(token => {
    switch (token.type) {
      case "text":
      case "escape":
      case "codespan":
        return "tokens" in token && token.tokens ? inline(token.tokens) : token.text;
      case "br": return " ";
      case "html":
      case "image": return "";
      case "link":
        if (/^(?:https?:\/\/|www\.|mailto:)/i.test(token.text)) return "";
    }
    return "tokens" in token && token.tokens ? inline(token.tokens) : "";
  }).join("");
}

function chunksOf(block: string): string[] {
  // Keep the opening sentence short enough to start speaking before the rest is generated.
  const sentences = block.split(/(?<=[.!?])\s+/u);
  const parts: string[] = [];
  for (const sentence of sentences) {
    let words = "";
    for (const word of sentence.trim().split(/\s+/u)) {
      if (words && words.length + word.length + 1 > 200) { parts.push(words); words = ""; }
      if (word.length > 200) {
        if (words) { parts.push(words); words = ""; }
        const chars = Array.from(word);
        for (let i = 0; i < chars.length; i += 200) parts.push(chars.slice(i, i+200).join(""));
      } else if (word) words += (words ? " " : "") + word;
    }
    if (words) parts.push(words);
  }
  return parts;
}

export function parseMarkdown(source: string, filename = ""): Narration {
  const raw = source.replace(/^\uFEFF/u,"").replace(/\r\n?/g,"\n")
    .replace(/^---[^\S\n]*\n[\s\S]*?\n(?:---|\.\.\.)[^\S\n]*(?:\n|$)/u,"");
  const blocks: string[] = [];
  let title = "";
  function collect(tokens: Token[]) {
    for (const token of tokens) {
      switch (token.type) {
        case "list": for (const item of (token as Tokens.List).items) collect(item.tokens); break;
        case "blockquote": collect((token as Tokens.Blockquote).tokens); break;
        case "heading":
        case "paragraph":
        case "text": {
          const text = decodeHTML(token.tokens ? inline(token.tokens) : token.text).replace(/\s+/gu," ").trim();
          if (!text) break;
          if (token.type === "heading" && !title) title = text;
          blocks.push(text);
          break;
        }
      }
    }
  }
  collect(Lexer.lex(raw,{gfm:true}));
  return { title:title || filename.replace(/\.(md|markdown)$/i,"") || "Untitled", text:blocks.join("\n\n"), chunks:blocks.flatMap(chunksOf) };
}
