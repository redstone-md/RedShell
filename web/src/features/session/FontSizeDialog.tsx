import { Dialog } from "../../components/Dialog";
import { Button } from "../../components/Button";
import { FontStepper } from "../settings/FontStepper";

/** "Font size" from the session's overflow menu: the same stepper as Settings → Appearance. */
export function FontSizeDialog({ onClose }: { onClose: () => void }) {
  return (
    <Dialog title="Terminal font size" onClose={onClose}>
      <div className="flex justify-center py-2">
        <FontStepper />
      </div>
      <Button onClick={onClose}>Done</Button>
    </Dialog>
  );
}
