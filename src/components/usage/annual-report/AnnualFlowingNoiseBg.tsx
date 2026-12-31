import { useEffect, useState } from "react";

let cachedNoiseDataUrl: string | null | undefined;

function getGrainNoiseDataUrl(): string | null {
  if (cachedNoiseDataUrl !== undefined) return cachedNoiseDataUrl;
  if (typeof document === "undefined") {
    cachedNoiseDataUrl = null;
    return null;
  }
  try {
    const size = 128;
    const canvas = document.createElement("canvas");
    canvas.width = size;
    canvas.height = size;
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      cachedNoiseDataUrl = null;
      return null;
    }
    const image = ctx.createImageData(size, size);
    const data = image.data;
    // 确定性伪随机（LCG）保证不同机器颗粒质感一致
    let seed = 0x51a9c3;
    for (let i = 0; i < data.length; i += 4) {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      const lum = (seed >>> 24) & 0xff;
      data[i] = lum;
      data[i + 1] = lum;
      data[i + 2] = lum;
      data[i + 3] = 255;
    }
    ctx.putImageData(image, 0, 0);
    cachedNoiseDataUrl = canvas.toDataURL("image/png");
  } catch {
    cachedNoiseDataUrl = null;
  }
  return cachedNoiseDataUrl;
}

/** 年度报告入口按钮的颗粒贴图；没有画布时为 null */
export function useGrainNoiseDataUrl(): string | null {
  const [noiseUrl, setNoiseUrl] = useState<string | null>(null);

  useEffect(() => {
    setNoiseUrl(getGrainNoiseDataUrl());
  }, []);

  return noiseUrl;
}
