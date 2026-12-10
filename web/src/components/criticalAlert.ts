/**
 * Alerta sonoro opcional do mosaico (US-9.1): dois bipes quando abre um alarme crítico.
 * Liga e desliga por navegador; vem desligado.
 */
import { useEffect, useRef, useState } from "react";
import type { Alarm } from "../api/types";

const KEY = "morfeu.alerta-sonoro";

let ctx: AudioContext | null = null;

/** Prepara o áudio; precisa vir de um clique (política de autoplay dos navegadores). */
export function unlockAudio() {
  try {
    ctx ??= new AudioContext();
    void ctx.resume();
  } catch {
    ctx = null;
  }
}

/** Dois bipes curtos de 880 Hz. */
export function beep() {
  if (!ctx) return;
  const t = ctx.currentTime;
  for (const start of [0, 0.3]) {
    const osc = ctx.createOscillator();
    const gain = ctx.createGain();
    osc.frequency.value = 880;
    gain.gain.setValueAtTime(0.0001, t + start);
    gain.gain.exponentialRampToValueAtTime(0.3, t + start + 0.02);
    gain.gain.exponentialRampToValueAtTime(0.0001, t + start + 0.2);
    osc.connect(gain).connect(ctx.destination);
    osc.start(t + start);
    osc.stop(t + start + 0.22);
  }
}

/** Preferência deste navegador. */
export function useSoundPreference(): [boolean, (on: boolean) => void] {
  const [on, setOn] = useState(() => {
    try {
      return localStorage.getItem(KEY) === "1";
    } catch {
      return false;
    }
  });
  const set = (v: boolean) => {
    if (v) unlockAudio();
    try {
      localStorage.setItem(KEY, v ? "1" : "0");
    } catch {
      /* sem armazenamento: vale até fechar a aba */
    }
    setOn(v);
  };
  return [on, set];
}

/** Chama `play` quando aparece um alarme crítico que não estava na leitura anterior. */
export function useCriticalAlert(
  alarms: Alarm[] | undefined,
  enabled: boolean,
  play: () => void = beep,
) {
  const seen = useRef<Set<string> | null>(null);
  useEffect(() => {
    if (!alarms) return;
    const critical = alarms.filter((a) => a.severity === "critical").map((a) => a.id);
    const prev = seen.current;
    seen.current = new Set(critical);
    if (prev && enabled && critical.some((id) => !prev.has(id))) play();
  }, [alarms, enabled, play]);
}
