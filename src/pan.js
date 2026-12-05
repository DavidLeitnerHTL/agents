export const DEFAULT_PAN = Object.freeze({ x: 0, y: 0, zoom: 1 });

const clamp = (value, min, max) => Math.min(max, Math.max(min, value));
const clampZoom = zoom => clamp(zoom, 0.6, 1.6);

function clampAxis(offset, viewportSize, scaledSize) {
  const visible = Math.min(120, viewportSize, scaledSize);
  return clamp(offset, visible - scaledSize, viewportSize - visible);
}

export function clampPan({ x, y, zoom }, viewport, content) {
  return {
    x: clampAxis(x, viewport.width, content.width * zoom),
    y: clampAxis(y, viewport.height, content.height * zoom),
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
