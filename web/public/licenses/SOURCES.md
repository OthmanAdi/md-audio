# Browser reader sources

md-audio is MIT licensed. The speech model and packages used by the reader have their own terms.

- [Kokoro.js](https://github.com/hexgrad/kokoro/tree/main/kokoro.js) and [Transformers.js](https://github.com/huggingface/transformers.js) provide the speech adapter. The browser downloads the [Kokoro ONNX model](https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX) and Heart voice assets separately.
- [Phonemizer.js](https://github.com/xenova/phonemizer.js/tree/6835144b7ee9043129222549c1ed2f6a27216278) includes a speech processing worker based on [eSpeak NG](https://github.com/espeak-ng/espeak-ng). The Apache wrapper license and eSpeak NG's GPL text are included here.
- ONNX Runtime Web loads its WebAssembly engine from the site. The MIT license and upstream 1.22.0 third-party notices accompany this distribution.
- Space Grotesk and IBM Plex Mono are served locally with their Open Font Licenses.
- The package lock in the project source identifies the dependency versions. See also the [main application bundle license report](../third-party-licenses.md).
