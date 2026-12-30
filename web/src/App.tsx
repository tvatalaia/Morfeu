/**
 * Raiz do painel: sessão, cache das consultas e rotas. Antes do login só aparecem o
 * assistente inicial, o login ou a troca obrigatória de senha.
 */
import { lazy, Suspense } from "react";
import { BrowserRouter, Route, Routes } from "react-router";
import { QueryClientProvider } from "@tanstack/react-query";
import { makeQueryClient } from "./api/queryClient";
import { AuthProvider } from "./auth/auth";
import { useAuth } from "./auth/context";
import { Shell } from "./components/Shell";
import { ChangePassword, Login, Setup } from "./pages/AuthPages";
import Multiview from "./pages/Multiview";

const ChannelDetail = lazy(() => import("./pages/ChannelDetail"));
const ChannelEditor = lazy(() => import("./pages/ChannelEditor"));
const Alarms = lazy(() => import("./pages/Alarms"));
const Presets = lazy(() => import("./pages/Presets"));
const Mpts = lazy(() => import("./pages/Mpts"));
const RemuxPage = lazy(() => import("./pages/Remux"));
const System = lazy(() => import("./pages/System"));
const Melhorias = lazy(() => import("./pages/Melhorias"));
const Diagnostico = lazy(() => import("./pages/Diagnostico"));
const Users = lazy(() => import("./pages/Admin").then((m) => ({ default: m.Users })));
const Tokens = lazy(() => import("./pages/Admin").then((m) => ({ default: m.Tokens })));
const Audit = lazy(() => import("./pages/Admin").then((m) => ({ default: m.Audit })));

function NotFound() {
  return (
    <div className="notice info">
      Esta página não existe. Volte ao <a href="/">mosaico</a>.
    </div>
  );
}

function Gate() {
  const { phase } = useAuth();
  if (phase === "loading") return <p className="muted boot">Carregando…</p>;
  if (phase === "setup") return <Setup />;
  if (phase === "login") return <Login />;
  if (phase === "change-password") return <ChangePassword />;
  return (
    <Routes>
      <Route element={<Shell />}>
        <Route index element={<Multiview />} />
        <Route path="canais/novo" element={<ChannelEditor />} />
        <Route path="canais/:id" element={<ChannelDetail />} />
        <Route path="canais/:id/editar" element={<ChannelEditor />} />
        <Route path="alarmes" element={<Alarms />} />
        <Route path="presets" element={<Presets />} />
        <Route path="mpts" element={<Mpts />} />
        <Route path="remux" element={<RemuxPage />} />
        <Route path="sistema" element={<System />} />
        <Route path="usuarios" element={<Users />} />
        <Route path="tokens" element={<Tokens />} />
        <Route path="auditoria" element={<Audit />} />
        <Route path="melhorias" element={<Melhorias />} />
        <Route path="diagnostico" element={<Diagnostico />} />
        <Route path="*" element={<NotFound />} />
      </Route>
    </Routes>
  );
}

const client = makeQueryClient();

export default function App() {
  return (
    <QueryClientProvider client={client}>
      <AuthProvider>
        <BrowserRouter>
          <Suspense fallback={<p className="muted boot">Carregando…</p>}>
            <Gate />
          </Suspense>
        </BrowserRouter>
      </AuthProvider>
    </QueryClientProvider>
  );
}
