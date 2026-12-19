-- Page de statut publique (`rl status --serve`).
-- Rien de secret ici : seuls des noms publics, des cibles de sondes web
-- et des compteurs.

-- Réglages de la page (une seule ligne).
CREATE TABLE status_settings (
    id             TINYINT UNSIGNED NOT NULL PRIMARY KEY DEFAULT 1,
    title          VARCHAR(255) NOT NULL,
    subtitle       VARCHAR(255) NOT NULL,
    interval_s     INT UNSIGNED NOT NULL,
    history_days   INT UNSIGNED NOT NULL,
    incidents      INT UNSIGNED NOT NULL,
    show_latency   BOOLEAN      NOT NULL,
    CONSTRAINT status_settings_single CHECK (id = 1)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Hôtes publiés : nom et groupe affichés à la place des noms internes.
CREATE TABLE status_hosts (
    host_id      BIGINT       NOT NULL PRIMARY KEY,
    public_name  VARCHAR(255) NOT NULL,
    public_group VARCHAR(255) NOT NULL,
    CONSTRAINT fk_status_hosts_host FOREIGN KEY (host_id) REFERENCES hosts (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Sondes web : http, https, tcp, ping.
CREATE TABLE status_probes (
    id           BIGINT AUTO_INCREMENT PRIMARY KEY,
    name         VARCHAR(255) NOT NULL UNIQUE,
    public_group VARCHAR(255) NOT NULL,
    kind         VARCHAR(8)   NOT NULL,
    target       VARCHAR(1024) NOT NULL,
    expect_code  SMALLINT UNSIGNED NULL,
    keyword      VARCHAR(255) NOT NULL,
    timeout_s    INT UNSIGNED NOT NULL,
    position     INT          NOT NULL DEFAULT 0
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Bilan par service et par jour (jours depuis le 1er janvier 1970, UTC). `service` vaut `h<id>` (hôte)
-- ou `s<id>` (sonde).
CREATE TABLE status_days (
    service     VARCHAR(32) NOT NULL,
    day         INT         NOT NULL,
    checks      INT UNSIGNED NOT NULL,
    ok          INT UNSIGNED NOT NULL,
    latency_ms  BIGINT UNSIGNED NOT NULL,
    PRIMARY KEY (service, day)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;

-- Incidents : un service hors ligne, de son début à son retour.
CREATE TABLE status_incidents (
    id          BIGINT AUTO_INCREMENT PRIMARY KEY,
    service     VARCHAR(32)  NOT NULL,
    name        VARCHAR(255) NOT NULL,
    started_at  BIGINT       NOT NULL,
    ended_at    BIGINT       NULL,
    reason      VARCHAR(255) NOT NULL,
    KEY ix_status_incidents_service (service, ended_at),
    KEY ix_status_incidents_started (started_at)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci;
