import { Minus, Plus } from "lucide-react";
import type { ReactNode } from "react";
import { FONT_SIZE, usePrefs } from "../../state/prefs";

/** A 32px `--secondary` cap in a 44px target, like the key bar's; 40% when it can't step further. */
function StepButton({ label, disabled, onClick, children }: { label: string; disabled: boolean; onClick: () => void; children: ReactNode }) {
  return (
    <button type="button" aria-label={label} disabled={disabled} onClick={onClick} className="group flex size-11 items-center justify-center disabled:opacity-40">
      <span className="flex size-8 items-center justify-center rounded-sm bg-secondary text-foreground transition-colors duration-(--dur-press) group-active:bg-accent">
        {children}
      </span>
    </button>
  );
}

/** (−) 13 (+): the terminal font size, 10–20px, remembered on this device. */
export function FontStepper() {
  const size = usePrefs((prefs) => prefs.fontSize);
  const setSize = usePrefs((prefs) => prefs.setFontSize);
  return (
    <div className="-mr-2 flex items-center" role="group" aria-label="Terminal font size">
      <StepButton label="Smaller" disabled={size <= FONT_SIZE.min} onClick={() => setSize(size - 1)}>
        <Minus size={16} aria-hidden />
      </StepButton>
      <output className="w-8 text-center text-body tabular" aria-live="polite">
        {size}
      </output>
      <StepButton label="Larger" disabled={size >= FONT_SIZE.max} onClick={() => setSize(size + 1)}>
        <Plus size={16} aria-hidden />
      </StepButton>
    </div>
  );
}
