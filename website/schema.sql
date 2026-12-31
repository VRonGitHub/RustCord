-- Donations through PayPal (lib/paypal.js). Nothing about who paid, apart from the Discord account
-- they connected for it.
CREATE TABLE IF NOT EXISTS payments (
  id       TEXT    NOT NULL, -- PayPal's transaction number
  status   TEXT    NOT NULL, -- Pending while PayPal holds it, Completed; Denied, Failed, Expired
                             -- or Voided; Refunded, Reversed or Canceled_Reversal
  parent   TEXT,             -- for the last three: the number of the donation
  amount   REAL    NOT NULL, -- as paid, in `currency`; less than zero for money that went back
  currency TEXT    NOT NULL,
  cents    INTEGER,          -- a donation's whole amount in US cents
  receiver TEXT    NOT NULL, -- the PayPal account it went to (its merchant ID)
  received INTEGER NOT NULL, -- Unix time
  donor    TEXT,             -- the code of who connected Discord first
  PRIMARY KEY (id, status)
);

-- Who connected Discord before donating (lib/discord.js).
CREATE TABLE IF NOT EXISTS donors (
  code    TEXT    PRIMARY KEY, -- goes to PayPal and comes back with the payment
  discord TEXT    NOT NULL,    -- the account's ID
  name    TEXT    NOT NULL,    -- its name then; empty for one that isn't shown
  token   TEXT,                -- Discord's permission to add them to the server, until it's used
  started INTEGER NOT NULL,    -- Unix time
  role    TEXT                 -- once they donated: 'given', or why Discord refused
);

-- The RAM leaderboard (lib/ram.js): the people who joined it in RustCord's settings.
CREATE TABLE IF NOT EXISTS ram (
  discord  TEXT    NOT NULL, -- the account's ID
  system   TEXT    NOT NULL, -- windows, macos or linux; each has its own list
  name     TEXT    NOT NULL, -- the account's name on Discord; empty for one that isn't shown
  picture  TEXT,             -- its picture's hash there
  secret   TEXT    NOT NULL UNIQUE, -- SHA-256 of what their RustCord reports with
  mb       REAL,             -- its record: the lowest average memory from 10 MB on; none until the first report
  recorded INTEGER,          -- when that was reported (Unix time)
  low      REAL,             -- its lowest average below 10 MB, if there ever was one
  low_at   INTEGER,          -- when that was
  reported INTEGER,          -- when RustCord last reported
  joined   INTEGER NOT NULL, -- when they joined
  checked  INTEGER NOT NULL, -- when the name and the picture came from Discord
  PRIMARY KEY (discord, system)
);

-- Accounts the RustCord team took off the leaderboard. They can join it, but nobody sees them.
CREATE TABLE IF NOT EXISTS ram_hidden (
  discord TEXT PRIMARY KEY
);

-- The leaderboard as everybody gets it.
CREATE TABLE IF NOT EXISTS ram_list (
  id   INTEGER PRIMARY KEY CHECK (id = 1),
  made INTEGER NOT NULL, -- Unix time; 0 when somebody has left since
  body TEXT    NOT NULL  -- JSON
);
