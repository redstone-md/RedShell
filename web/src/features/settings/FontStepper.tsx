import { Minus, Plus } from "lucide-react";
import { Button } from "../../components/Button";
import { FONT_SIZE, usePrefs } from "../../state/prefs";

/** (−) 13 (+): the terminal font size, 10–20px, remembered on this device. */
export function FontStepper() {
  const size = usePrefs((prefs) => prefs.fontSize);
  const setSize = usePrefs((prefs) => prefs.setFontSize);
  return (
    <div className="flex items-center gap-1" role="group" aria-label="Terminal font size">
      <Button variant="ghost" size="icon" aria-label="Smaller" disabled={size <= FONT_SIZE.min} onClick={() => setSize(size - 1)}>
        <Minus size={18} aria-hidden />
      </Button>
      <output className="w-8 text-center text-body tabular" aria-live="polite">
        {size}
      </output>
      <Button variant="ghost" size="icon" aria-label="Larger" disabled={size >= FONT_SIZE.max} onClick={() => setSize(size + 1)}>
        <Plus size={18} aria-hidden />
      </Button>
    </div>
  );
}
