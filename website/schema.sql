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
