import { highlightCode, type HighlightRequest } from "./highlight";

self.onmessage = ({ data }: MessageEvent<HighlightRequest>) => self.postMessage(highlightCode(data));
