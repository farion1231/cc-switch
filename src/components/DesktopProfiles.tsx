import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { toast } from "@/lib/toast";
import { AppGlyph } from "@/components/shell/AppGlyph";

type Profile = { id: string; name: string; root: string };
const queryKey = ["desktop-profiles"];
const windows =
  typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);
const es =
  typeof navigator !== "undefined" && navigator.language.startsWith("es");
const tr = (en: string, spanish: string) => (es ? spanish : en);
export function useDesktopProfiles() {
  return (
    useQuery({
      queryKey,
      enabled: windows,
      queryFn: () => invoke<Profile[]>("desktop_profiles"),
    }).data ?? []
  );
}
async function launch(id: string) {
  try {
    await invoke("launch_desktop_profile", { id });
  } catch (e) {
    toast.error(String(e));
  }
}
export function ProfileLinks({ collapsed }: { collapsed: boolean }) {
  const profiles = useDesktopProfiles();
  return (
    <>
      {profiles.map((p) => (
        <button
          type="button"
          key={p.id}
          title={p.name}
          aria-label={p.name}
          className="flex h-9 items-center gap-2 rounded-md px-3 text-sm hover:bg-subtle"
          onClick={() => void launch(p.id)}
        >
          <AppGlyph app="claude-desktop" size={18} />
          {!collapsed && <span className="truncate">{p.name}</span>}
        </button>
      ))}
    </>
  );
}
export function ProfileConfig() {
  const profiles = useDesktopProfiles(),
    client = useQueryClient();
  const [draft, set] = useState<Profile | null>(null);
  const [busy, lock] = useState(false);
  if (!windows) return null;
  async function save(p: Profile, remove = false) {
    lock(true);
    try {
      await invoke("save_desktop_profile", {
        id: p.id || null,
        name: p.name,
        root: p.root || null,
        remove,
      });
      await client.invalidateQueries({ queryKey });
      set(null);
    } catch (e) {
      toast.error(String(e));
    } finally {
      lock(false);
    }
  }
  const btn = "rounded-md border px-2 py-1 hover:bg-subtle disabled:opacity-50";
  return (
    <div className="space-y-3 p-4 text-sm">
      <strong>
        {tr("Claude Desktop profiles", "Perfiles de Claude Desktop")}
      </strong>
      <p>
        {tr(
          "Create a separate official profile. No accounts or chats are copied. Usage covers recorded Code sessions only.",
          "Crea un perfil oficial independiente. No se copian cuentas ni chats. Usage solo incluye sesiones de Code con registros.",
        )}
      </p>
      {profiles.map((p) => (
        <div key={p.id} className="flex flex-wrap items-center gap-2">
          <div className="min-w-0 flex-1">
            <strong>{p.name}</strong>
            <div className="truncate text-xs" title={p.root}>
              {p.root}
            </div>
          </div>
          <button
            type="button"
            className={btn}
            onClick={() => void launch(p.id)}
          >
            {tr("Launch", "Abrir")}
          </button>
          <button type="button" className={btn} onClick={() => set(p)}>
            {tr("Manage", "Gestionar")}
          </button>
        </div>
      ))}
      {draft ? (
        <div className="flex flex-wrap items-center gap-2">
          <input
            className="rounded border bg-transparent p-2"
            maxLength={48}
            placeholder={tr("Profile name", "Nombre")}
            value={draft.name}
            onChange={(e) => set({ ...draft, name: e.target.value })}
          />
          {!draft.id && (
            <button
              type="button"
              className={btn}
              onClick={async () => {
                try {
                  const root = await open({ directory: true, multiple: false });
                  if (root) set({ ...draft, root });
                } catch (e) {
                  toast.error(String(e));
                }
              }}
            >
              {draft.root ||
                tr("Choose folder (optional)", "Elegir carpeta (opcional)")}
            </button>
          )}
          <button
            type="button"
            className={btn}
            disabled={busy || !draft.name.trim()}
            onClick={() => void save(draft)}
          >
            {tr("Save", "Guardar")}
          </button>
          <button type="button" className={btn} onClick={() => set(null)}>
            {tr("Cancel", "Cancelar")}
          </button>
          {draft.id && (
            <button
              type="button"
              disabled={busy}
              className={btn}
              onClick={() => void save(draft, true)}
            >
              {tr("Unlink (keep files)", "Desvincular y conservar archivos")}
            </button>
          )}
        </div>
      ) : (
        <button
          type="button"
          className={btn}
          onClick={() => set({ id: "", root: "", name: "" })}
        >
          + {tr("Clone Claude Desktop", "Clonar Claude Desktop")}
        </button>
      )}
    </div>
  );
}
