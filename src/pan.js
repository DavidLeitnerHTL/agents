export const DEFAULT_PAN = Object.freeze({ x: 0, y: 0, zoom: 1 });
export const MIN_ZOOM = 0.6;
export const HOME_MARGIN = 24;

const clamp = (value, min, max) => Math.min(max, Math.max(min, value));
const clampZoom = zoom => clamp(zoom, MIN_ZOOM, 1.6);

function clampAxis(offset, viewportSize, scaledSize) {
  const visible = Math.min(120, viewportSize, scaledSize);
  return clamp(offset, visible - scaledSize, viewportSize - visible);
}

export function clampPan({ x, y, zoom }, viewport, content) {
  const left = (content.x ?? 0) * zoom;
  const top = (content.y ?? 0) * zoom;
  return {
    x: clampAxis(x + left, viewport.width, content.width * zoom) - left,
    y: clampAxis(y + top, viewport.height, content.height * zoom) - top,
    zoom,
  };
}

export function homePan(viewport, content, margin = HOME_MARGIN) {
  if (!content?.width || !content?.height || !viewport.width || !viewport.height) return DEFAULT_PAN;
  const insetX = Math.min(margin, viewport.width / 2);
  const insetY = Math.min(margin, viewport.height / 2);
  const zoom = Math.max(MIN_ZOOM, Math.min(1,
    (viewport.width - 2 * insetX) / content.width,
    (viewport.height - 2 * insetY) / content.height));
  return {
    x: (viewport.width - content.width * zoom) / 2 - (content.x ?? 0) * zoom,
    y: insetY - (content.y ?? 0) * zoom,
    zoom,
  };
}

export function zoomAt(pan, point, requestedZoom) {
  const zoom = clampZoom(requestedZoom);
  const ratio = zoom / pan.zoom;
  return {
    x: point.x - (point.x - pan.x) * ratio,
    y: point.y - (point.y - pan.y) * ratio,
    zoom,
  };
}

export function wheelZoom(zoom, deltaY, deltaMode, pageHeight) {
  const unit = deltaMode === 1 ? 16 : deltaMode === 2 ? pageHeight : 1;
  const pixels = clamp(deltaY * unit, -150, 150);
  return clampZoom(zoom * Math.exp(-pixels * 0.001));
}

export function glideStep({ x, y, vx, vy }, elapsedMs) {
  const friction = 0.013;
  const decay = Math.exp(-friction * elapsedMs);
  const travel = (1 - decay) / friction;
  return { x: x + vx * travel, y: y + vy * travel, vx: vx * decay, vy: vy * decay };
}

export function sanitizePan(saved) {
  return {
    x: Number.isFinite(saved?.x) ? saved.x : DEFAULT_PAN.x,
    y: Number.isFinite(saved?.y) ? saved.y : DEFAULT_PAN.y,
    zoom: Number.isFinite(saved?.zoom) ? clampZoom(saved.zoom) : DEFAULT_PAN.zoom,
  };
}
