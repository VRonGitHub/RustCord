-- Donations through PayPal (lib/paypal.js). Nothing about who paid.
CREATE TABLE IF NOT EXISTS payments (
  id       TEXT    NOT NULL, -- PayPal's transaction number
  status   TEXT    NOT NULL, -- Completed, Refunded, Reversed or Canceled_Reversal
  parent   TEXT,             -- for the last three: the number of the donation
  amount   REAL    NOT NULL, -- as paid, in `currency`; less than zero for money that went back
  currency TEXT    NOT NULL,
  cents    INTEGER,          -- a donation's whole amount in US cents
  receiver TEXT    NOT NULL, -- the PayPal account it went to (its merchant ID)
  received INTEGER NOT NULL, -- Unix time
  PRIMARY KEY (id, status)
);
