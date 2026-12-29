import { lazy, Suspense, type ComponentType, type ReactNode } from "react";
import { m } from "@/paraglide/messages.js";
import { Button } from "./Button";
import { Spinner } from "./Spinner";

function LazyChunkFallback() {
  return (
    <div className="flex flex-1 h-full flex-col items-center justify-center gap-3 p-6 text-center text-sm text-subtext">
      <p role="alert" className="m-0">{m.model_picker_unavailable()}</p>
      <Button onClick={() => window.location.reload()}>{m.app_retry()}</Button>
    </div>
  );
}

export function LazyViewFallback() {
  return (
    <div className="flex flex-1 h-full items-center justify-center">
      <Spinner />
    </div>
  );
}

export function LazyBoundary({
  children,
  fallback = <LazyViewFallback />,
}: {
  children: ReactNode;
  fallback?: ReactNode;
}) {
  return <Suspense fallback={fallback}>{children}</Suspense>;
}

export function lazyView<T extends (props: never) => ReactNode>(
  loader: () => Promise<{ default: T }>,
  name: string,
) {
  return lazy<ComponentType<Parameters<T>[0]>>(() =>
    loader()
      .then((mod) => ({ default: mod.default as ComponentType<Parameters<T>[0]> }))
      .catch((error: unknown) => {
        console.error(`${name} failed to load`, error);
        return { default: LazyChunkFallback as ComponentType<Parameters<T>[0]> };
      }),
  );
}
