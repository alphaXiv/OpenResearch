import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useState, type ComponentProps } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { cn } from "@/components/ui/cn";

const nearby = { rootMargin: "1250px", scrollMargin: "1250px" };
const PLACEHOLDER = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='160' height='120'/>";
const withoutVersion = (src: string) => src.split("&v=")[0];

export function Picture({ ref, src = "", className, loading, onLoad, onError, ...props }: ComponentProps<"img">) {
  const { isOnMachine, pictureAddress, workspaceKey, queryClient } = useWorkspace();
  const onMachine = isOnMachine(src);
  const [element, setElement] = useState<HTMLImageElement | null>(null);
  const [near, setNear] = useState(loading !== "lazy");
  const askedAgain = useRef("");

  const copy = useQuery({
    queryKey: workspaceKey("picture", src),
    queryFn: ({ signal }) => pictureAddress(src, signal),
    enabled: onMachine && near,
    retry: true,
    staleTime: 0,
    gcTime: Infinity,
    refetchOnWindowFocus: false,
    placeholderData: (shown, previous) => withoutVersion(String(previous?.queryKey[3])) === withoutVersion(src) ? shown : undefined,
  }, queryClient);

  useEffect(() => {
    if (near || !onMachine || !element) return undefined;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) setNear(true);
    }, nearby);
    observer.observe(element);
    return () => observer.disconnect();
  }, [near, onMachine, element]);

  if (!onMachine) return <img {...props} ref={ref} src={src || undefined} className={className} loading={loading} onLoad={onLoad} onError={onError} />;

  const waiting = copy.data === undefined || (copy.data === null && (!near || copy.isFetching));
  return (
    <img
      {...props}
      ref={(image) => {
        setElement(image);
        if (typeof ref === "function") return ref(image);
        if (ref) ref.current = image;
      }}
      src={waiting ? PLACEHOLDER : (copy.data ?? "data:,")}
      aria-busy={waiting || undefined}
      className={cn(className, waiting && "bg-surface motion-safe:animate-pulse")}
      onLoad={waiting ? undefined : onLoad}
      onError={(event) => {
        if (!copy.data || askedAgain.current === src) {
          onError?.(event);
          return;
        }
        askedAgain.current = src;
        const image = event.currentTarget;
        const failed = image.src;
        void copy.refetch().then(({ data }) => { if (data && image.src === failed) image.src = data; });
      }}
    />
  );
}
