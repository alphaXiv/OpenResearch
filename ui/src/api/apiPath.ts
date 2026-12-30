import { routes, type Routes } from "./api.gen";

export function fillPath(template: string, params: object | null): string {
  const values = new Map<string, unknown>(Object.entries(params ?? {}));
  return template.replace(/\{(\*?)(\w+)\}/g, (_, wildcard: string, key: string) => {
    const value = values.get(key);
    if (typeof value !== "string" && typeof value !== "number") throw new Error(`${template} needs ${key}`);
    return wildcard ? String(value).split("/").map(encodeURIComponent).join("/") : encodeURIComponent(value);
  });
}

export const routePath = <K extends keyof Routes>(name: K, params: Routes[K]["params"]) => fillPath(routes[name], params);
