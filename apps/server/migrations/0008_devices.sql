-- 端末の、いまのログイン（auth.sessions.id）。端末を外すときに、そのログインも終わらせる。
alter table fuminel.devices add column login uuid;

-- 復元コードで加わった端末か。だれも承認していないので、外れたあとも、いたことをほかの端末に伝える。
alter table fuminel.devices add column by_words boolean not null default false;
-- 復元コードで加わっていた端末の名前。ほかの端末なら null
alter table fuminel.removed add column label text;
