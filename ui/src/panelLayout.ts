export const PANEL_MIN_WIDTH = 360;
export const RAIL_DEFAULT_WIDTH = 300;
export const RAIL_MIN_WIDTH = 220;
export const RAIL_MAX_WIDTH = 480;
export const CHAT_MIN_SPACE = 380;

export const clampRailWidth = (width: number) => Math.round(Math.min(Math.max(width, RAIL_MIN_WIDTH), RAIL_MAX_WIDTH));

export const railWidthBesidePanel = (width: number) => width - CHAT_MIN_SPACE - PANEL_MIN_WIDTH;

export function sideChatPanelWidth(): number {
  return Math.max(500, Math.round(window.innerWidth * 0.33));
}

export function initialPanelWidth(): number {
  return Math.max(PANEL_MIN_WIDTH, Math.min(480, Math.round(window.innerWidth * 0.25)));
}
