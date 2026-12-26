-- The person's light, dark or system choice belongs to the account.
--
-- One choice for the console, the front page and the web chat. NULL = never chosen: the page
-- follows the server's `ui.theme.mode`. The web chat used to keep it in its settings
-- (`chat_settings.settings`, a JSON object written without spaces), so any choice made there is
-- copied over; the chat settings still read and write it, as another name for this column.
ALTER TABLE users ADD COLUMN theme TEXT CHECK (theme IS NULL OR theme IN ('light', 'dark', 'system'));

UPDATE users SET theme = (
    SELECT CASE
        WHEN s.settings LIKE '%"theme":"light"%' THEN 'light'
        WHEN s.settings LIKE '%"theme":"dark"%' THEN 'dark'
        WHEN s.settings LIKE '%"theme":"system"%' THEN 'system'
    END
    FROM chat_settings s WHERE s.user_id = users.id
)
WHERE theme IS NULL AND EXISTS (SELECT 1 FROM chat_settings s WHERE s.user_id = users.id);
