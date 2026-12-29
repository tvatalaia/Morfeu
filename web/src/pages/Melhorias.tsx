/** Menu Melhorias: versões do Morfeu e o que mudou em cada uma (como no Chronos). */
import { VersionsPanel } from "../components/Versions";

export default function Melhorias() {
  return (
    <>
      <div className="page-head">
        <div>
          <h1>Melhorias</h1>
          <p className="muted">
            O que mudou em cada versão. O servidor atualiza sozinho, com backup antes de instalar, e
            os canais seguem no ar.
          </p>
        </div>
      </div>
      <VersionsPanel />
    </>
  );
}
