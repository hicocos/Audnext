import { useState } from "react";
import { Camera } from "lucide-react";
import { AvatarDialog } from "@/components/AvatarDialog";
import { AccountAvatar } from "@/components/layout/AccountMenu";
import { useApp } from "@/contexts/AppContext";

export function AvatarEditor() {
  const { profile, saveAvatar } = useApp();
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="edit-avatar" aria-label="修改头像" onClick={() => setOpen(true)}>
        <AccountAvatar />
        <span>
          <Camera size={13} aria-hidden="true" />
        </span>
      </button>
      {open && (
        <AvatarDialog
          title="修改头像"
          current={(reset) => <AccountAvatar initialOnly={reset} />}
          resetHint={profile?.avatar_id ? "将恢复为用户名首字头像" : undefined}
          onSave={saveAvatar}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}
