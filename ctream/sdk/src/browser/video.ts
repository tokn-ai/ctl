import { record } from "../model.js";
import { abortable, waitUntil } from "./lifecycle.js";

export interface BrowserScreenshot {
  width: number;
  height: number;
  mime_type: "image/png";
  blob: Blob;
}

export function isBrowserScreenshot(value: unknown): value is BrowserScreenshot {
  return record(value) && value.mime_type === "image/png" && value.blob instanceof Blob &&
    typeof value.width === "number" && typeof value.height === "number";
}

/** Decode only when the app requests pixels. Apps can independently attach the stream to a video element. */
export class BrowserVideo {
  readonly stream = new MediaStream();
  #video?: HTMLVideoElement;
  #lastMutation = 0;
  #lastScreenshot = 0;

  mutated(): void { this.#lastMutation++; }

  async capture(signal: AbortSignal): Promise<BrowserScreenshot> {
    if (signal.aborted) throw signal.reason;
    let video = this.#video;
    if (!video) {
      video = document.createElement("video");
      video.muted = true;
      video.playsInline = true;
      video.srcObject = this.stream;
      this.#video = video;
    }
    await abortable(video.play(), signal);
    await waitUntil(video, "loadeddata", () => video.readyState >= 2 && video.videoWidth > 0, signal);
    const generation = this.#lastMutation;
    if (generation !== this.#lastScreenshot && typeof video.requestVideoFrameCallback === "function") {
      await nextFrame(video, signal);
    }
    if (signal.aborted) throw signal.reason;
    const {videoWidth: width, videoHeight: height} = video;
    if (!width || !height || width > 16384 || height > 16384 || width * height > 33554432) {
      throw new Error("unsupported ctream video size");
    }
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("browser cannot capture video frames");
    context.drawImage(video, 0, 0, width, height);
    const png = new Promise<Blob>((resolve, reject) => canvas.toBlob(blob => {
      if (blob) resolve(blob);
      else reject(new Error("browser could not encode the video frame"));
    }, "image/png"));
    const blob = await abortable(png, signal);
    this.#lastScreenshot = generation;
    return {width, height, mime_type: "image/png", blob};
  }

  close(): void {
    if (this.#video) {
      this.#video.pause();
      this.#video.srcObject = null;
    }
    for (const track of this.stream.getTracks()) track.stop();
  }
}

function nextFrame(video: HTMLVideoElement, signal: AbortSignal): Promise<void> {
  if (signal.aborted) return Promise.reject(signal.reason);
  return new Promise((resolve, reject) => {
    const finish = () => {
      clearTimeout(timer);
      video.cancelVideoFrameCallback(frame);
      signal.removeEventListener("abort", aborted);
      resolve();
    };
    const aborted = () => { reject(signal.reason); finish(); };
    // Static screens can legitimately have no newer frame after input.
    const timer = setTimeout(finish, 250);
    const frame = video.requestVideoFrameCallback(finish);
    signal.addEventListener("abort", aborted, {once: true});
  });
}
