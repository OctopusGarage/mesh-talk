// Only the selected row may finish an asynchronous read and start playback.
let release: (() => void) | undefined;
export function selectVoice(next?: () => void) {
  release?.();
  release = next;
  return () => {
    if (release === next) release = undefined;
  };
}
