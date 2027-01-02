# Fixing PTX codes

One entry per code: what usually fixes it, with a small example. What each
code covers, and its severity, is in the
[usage guide](usage.md#ptx-codes).

The examples are made up for this page. A finding's `evidence:` line shows
where Odoo changed in your case: read that place first.

## PTX-M001: A dependency is gone

Look at the suggestion first: it names the module that took over the old
one's fields. Change `depends`, then run Pontix again, because the findings
that follow from the old dependency stay until you do. If the module comes
from OCA or a vendor, check whether it has been ported, and give its folder
with `--deps-to`.

```diff
-"depends": ["hr_contract"],
+"depends": ["hr"],
```

## PTX-M002: The manifest version is of another series

Set the version to the target series once the module is ported. Until then
Odoo skips the module and says nothing, so a "clean" install proves nothing.

```diff
-"version": "18.0.1.2.0",
+"version": "19.0.1.0.0",
```

## PTX-M003: Migration scripts of earlier versions

Odoo runs the scripts of every version above the installed one, up to the
new one. So on the way from 18.0.1.0.0 to 19.0.1.0.0 it runs
`migrations/18.0.1.1.0/` too, on 19.0 code; on a database already at
18.0.1.1.0 it does not.

- **For the series you come from**: keep them while a database may still have
  an older version of the module, and check that they work in 19.0. Once every
  database is past them, delete them.
- **For earlier series**: nothing runs them when you upgrade from 18.0. You
  can delete them.

What this upgrade itself needs goes under the new version, such as
`migrations/19.0.1.0.0/pre-migration.py`.

## PTX-M004: The class gets another model name

From 19.0 on, an `_inherit` list no longer names the model: without `_name`,
the name comes from the class. Write a single `_inherit` as a string. If you
really inherit from several models, set `_name`.

```diff
 class User(models.Model):
-    _inherit = ["res.users"]
+    _inherit = "res.users"
```

## PTX-M005: Odoo cannot read the manifest

A manifest must be one literal dictionary: no variables, function calls or
f-strings. Write the values out.

```diff
-VERSION = "19.0.1.0.0"
-{"name": "My module", "version": VERSION}
+{"name": "My module", "version": "19.0.1.0.0"}
```

## PTX-M006: Only an old-style manifest

Rename `__openerp__.py` to `__manifest__.py`.

## PTX-M007: An import points to nothing

Search the target source for the name: it often moved to another addon or
file. If core no longer offers it, copy the few lines you need into your own
module, or use the public API that replaced it.

```diff
-from odoo.addons.web_editor.tools import get_video_embed_code
+from odoo.addons.html_editor.tools import get_video_embed_code
```

If the import points inside your own module, a file is missing or misnamed.

## PTX-M101: A model is gone

If the message names a module, the model only moved: add that module to
`depends`. Otherwise core dropped it. Find what the feature became in the
target (the commit that removed the model usually says), and move your code
there, or drop the part that extended it.

## PTX-M102: A model was probably merged or renamed

Open the suggested model in the target source and check that it does the same
job: the suggestion is a likely match, not a promise. Then rename it
everywhere: `_inherit`, comodels, `env[...]`, `model=` in XML, and the
external ids in `ir.model.access.csv`.

```diff
-    _inherit = "procurement.group"
+    _inherit = "stock.reference"
```

Fields of the old model may have new names too. Fix the model first, then run
Pontix again.

## PTX-M103: Core now has a model with this name

Two modules cannot own one model. Either extend the core model and drop what
it already does, or rename yours. Renaming needs a migration script for the
table, and for the records that name the model.

## PTX-M104: SQL constraints are ignored

Declare each one as a class attribute. Its name must start with an underscore.
Odoo's own `upgrade_code` tool makes this change for you.

```diff
-    _sql_constraints = [
-        ("code_uniq", "UNIQUE(code)", "The code must be unique."),
-    ]
+    _code_uniq = models.Constraint(
+        "UNIQUE(code)",
+        "The code must be unique.",
+    )
```

Rows added while the constraint was missing may break it: check the data
before you upgrade.

## PTX-F201: A field is gone

Open the place in the evidence and see how core gets the value now. Common
answers: the field moved to another model, became a computed value, or the
feature was dropped. A suggestion marked `low` is only a hint.

A warning on `vals.get("group_id")` or `"group_id" in vals` means nothing
fails there: the key never comes, so that branch no longer runs. Read what
replaced the field, or delete the branch.

## PTX-F202: A field was probably renamed

Rename it wherever the finding lists it: Python, views, domains and reports.
Check the type too. A name that went from singular to plural often means
`Many2one` became `Many2many`.

```diff
-users = group.users
+users = group.user_ids
```

```diff
-line.tax_id = tax
+line.tax_ids = tax
```

## PTX-F203: A core field changed type

Declare the field with core's new type and leave out the arguments of the old
one, or stop redeclaring it. Code that reads the value may need changes as well.

## PTX-F205: You redeclare a field core dropped

Your declaration used to adjust a core field. Now it creates a new one that
nothing in core fills or reads. Remove it, or keep it on purpose with a full
declaration (label, type and compute of your own).

## PTX-F206: A field parameter does nothing any more

Odoo only logs a warning, so the behavior you asked for is silently off.
Replace or remove the parameter.

```diff
 city_id = fields.Many2one(
     "res.city",
-    auto_join=True,
+    bypass_search_access=True,
 )
```

`bypass_search_access` skips the access rights of the other model when
searching. Keep it only if you wanted that.

## PTX-F207: Core now has a field you added

The message says which of three cases it is.

**Another type or comodel.** Odoo keeps the declaration that loads last, so
either core or your module gets a field it does not expect. Rename yours.

As an error, both keep their values in the column of the same name. Core loads
first and converts it: text that is no number, or an id the other model does not
have, stops the upgrade there, before any migration script of your module runs.
So rename the column before you upgrade, in the source version or by hand:

```sql
ALTER TABLE sale_order RENAME COLUMN reviewer_id TO custom_reviewer_id;
```

**The same type, but core's is computed.** Odoo merges the two declarations, so
yours takes core's `compute` and is no longer stored. The old values stay in the
column, but nothing reads them. Use core's field, or rename yours and move the
values:

```python
# migrations/19.0.1.0.0/pre-migration.py
def migrate(cr, version):
    cr.execute("ALTER TABLE sale_order_line RENAME COLUMN cost TO custom_cost")
```

**Alike (info).** Core may now do what your module adds. Compare the two, and
drop the field, or the module, if it does.

## PTX-F208: Core no longer accepts a value you use

In a data file, Odoo raises `ValueError` when it loads it, so the module does
not install. Use one of the values the message lists. Core's own settings
actions simply dropped `inline`, which leaves the default, `current`:

```diff
 <record id="action_my_settings" model="ir.actions.act_window">
     <field name="res_model">res.config.settings</field>
-    <field name="target">inline</field>
 </record>
```

In Python, writing the value raises the same error. A warning means the code
only compares with it: nothing fails, but the test always gives the same
answer. Look for what took the value's place: a locked purchase order is no
longer in the state `done`, it has `locked` set.

```diff
-if order.state == "done":
+if order.locked:
```

## PTX-P401: You extend a method that is gone

`super()` raises `AttributeError`. Find what core calls instead: the evidence
shows the old definition, and its callers in the target lead to the new one.
Move your logic there.

## PTX-P402: A method takes other parameters

Match the target's signature and what you pass to `super()`.

```diff
-    def _prepare_procurement_values(self, group_id=False):
-        values = super()._prepare_procurement_values(group_id=group_id)
+    def _prepare_procurement_values(self):
+        values = super()._prepare_procurement_values()
```

If you used the dropped parameter, get its value another way: from the record
or from the context.

Methods of `BaseModel` change too. In 19.0 `name_search` takes `domain`, not
`args`, and the search bar passes it by that name, so renaming it only in the
`super()` call is not enough. `_search` gets new keywords whenever Odoo reads
a record: take what you do not use as `**kwargs`, and pass it on.

```diff
-    def name_search(self, name='', args=None, operator='ilike', limit=100):
-        return super().name_search(name, args=args, operator=operator, limit=limit)
+    def name_search(self, name='', domain=None, operator='ilike', limit=100):
+        return super().name_search(name, domain=domain, operator=operator, limit=limit)

-    def _search(self, domain, offset=0, limit=None, order=None):
-        return super()._search(domain, offset, limit, order)
+    def _search(self, domain, offset=0, limit=None, order=None, **kwargs):
+        return super()._search(domain, offset, limit, order, **kwargs)
```

## PTX-P403: Core changed what the method does

Nothing fails, and that is the risk. Compare the method in both versions (the
evidence gives both places):

- Your override replaces the method: it may be a copy of the old code. Bring
  in what core added, or call `super()` and change only the result.
- Your override calls `super()`: check that what you rely on before and after
  the call is still true.

## PTX-P404: Nothing calls your method any more

Core dropped the method, so your override is dead code and the feature it gave
is gone. Find the new hook in the target and move the logic, or delete it.

## PTX-A101: A framework name or method is gone

Replace it with what the target offers.

```diff
-from odoo.fields import first
-bank = first(partner.bank_ids)
+bank = partner.bank_ids[:1]
```

For a button that calls a missing method, change the button's `name=` or bring
the method back on your model.

## PTX-A102: A framework name is deprecated

It still works in this version. Change it now, while it is a warning.

```diff
-self._cr.execute(query)
-company = self._context.get("company_id")
+self.env.cr.execute(query)
+company = self.env.context.get("company_id")
```

In a controller, the same three on `request`:

```diff
-user_id = request.uid
+user_id = request.env.uid
```

```diff
-from odoo.osv import expression
-domain = expression.AND([domain, [("active", "=", True)]])
+from odoo.fields import Domain
+domain = Domain.AND([domain, [("active", "=", True)]])
```

```diff
-@http.route("/my/data", type="json", auth="user")
+@http.route("/my/data", type="jsonrpc", auth="user")
```

Odoo's `upgrade_code` tool makes this last change for you.

Buttons that call `toggle_active` should call `action_archive` or
`action_unarchive`.

## PTX-A103: A search method waits for old operators

Handle `in`, and return `NotImplemented` for the rest: Odoo then tries an
equivalent operator by itself. With `in` the value is a collection, and for a
boolean field it is always `[True]`.

```diff
 def _search_is_late(self, operator, value):
-    if operator == "=" and value:
-        return [("date_deadline", "<", fields.Date.today())]
-    return []
+    if operator != "in":
+        return NotImplemented
+    return [("date_deadline", "<", fields.Date.today())]
```

Test the filter with both "is set" and "is not set".

## PTX-A104: A configuration key is gone

Read the key the target declares. For demo data, 19.0 has `with_demo`, which
means the opposite of `without_demo`.

```diff
-if not config.get("without_demo"):
+if config.get("with_demo"):
```

## PTX-A105: A configuration key holds another kind of value

Use the value as it is now, without parsing it.

```diff
-names = config["db_name"].split(",")
+names = config["db_name"]
```

## PTX-A106: Binary fields hold raw content

From 20.0 on, a binary field gives you an object with the raw bytes. Do not
decode when reading, and do not encode when writing.

```diff
-data = base64.b64decode(self.file)
-self.image = base64.b64encode(content)
+data = self.file.content
+self.image = BinaryBytes(content)
```

`BinaryBytes` comes from `odoo.tools.binary`.

## PTX-A107: `create` gets a list

Use `@api.model_create_multi` and loop over the list. It works in 18.0 too,
so you can make this change before the upgrade.

```diff
-@api.model
-def create(self, vals):
-    if not vals.get("code"):
-        vals["code"] = self._next_code()
-    return super().create(vals)
+@api.model_create_multi
+def create(self, vals_list):
+    for vals in vals_list:
+        if not vals.get("code"):
+            vals["code"] = self._next_code()
+    return super().create(vals_list)
```

`super().create(vals_list)` now returns several records, so loop over them too.
Reading a value of them all at once raises `Expected singleton`. That is the
warning form of this code:

```diff
-    record = super().create(vals)
-    record.barcode = record.reference.replace("-", "")
-    return record
+    records = super().create(vals_list)
+    for record in records:
+        record.barcode = record.reference.replace("-", "")
+    return records
```

Saving one record in the form does not show it. Test with a parent record that
has two new lines, or call `create` with a list of two. A file import does not
show it either: Odoo tries again record by record.

## PTX-J101: A JavaScript module is gone

Find the new path in the target: files move between folders and addons more
often than they disappear. If the whole addon is gone, change `depends` too.

```diff
-import {MediaDialog} from "@web_editor/components/media_dialog/media_dialog";
+import {MediaDialog} from "@html_editor/main/media/media_dialog/media_dialog";
```

## PTX-J102: A JavaScript name is no longer exported

The import gives `undefined`, and the error shows up later, where you use it.
Look for the name in the target's file and its neighbors, or for what core uses
there now.

## PTX-J201: The OWL template you extend is gone

Search the target for the component that shows the same thing, and inherit its
template. If core split the template, your change may belong in one of the new
parts.

## PTX-J202: Your XPath finds nothing in the OWL template

Open the template in the target and point the XPath at an element that is
there. Prefer names and classes over positions: `//thead/tr/th[1]` breaks at
the next redesign.

```diff
-<xpath expr="//thead/tr/th[1]" position="after">
+<xpath expr="//th[hasclass('partner-line-name')]" position="after">
```

## PTX-J203: An OWL directive was removed

Use `t-out`. It escapes text by itself; wrap HTML you trust in `markup()` in
the component.

```diff
-<div t-raw="props.description"/>
+<div t-out="this.props.description"/>
```

## PTX-J301: Your patch changes a method that is gone

The patch now adds a method nobody calls. Find where the class does that work
in the target and patch that, or remove the patch.

## PTX-J302: A component declares static props

Declare them in the component with `useProps()`. `upgrade_code` does not do
this for you.

```diff
+import {Component, t, useProps} from "@odoo/owl";
+
 export class RecordBadge extends Component {
-    static props = {label: String, count: {type: Number, optional: true}};
+    props = useProps({
+        label: t.string(),
+        count: t.number().optional(),
+    });
 }
```

## PTX-J401: A bundle entry points to a missing file

Odoo stops building the whole bundle, so the page fails, not just your file.
Point `before`, `after` or `replace` at a file that exists in the target, or
add your file without a position.

```diff
 "web.assets_backend": [
-    ("after", "sale/static/src/old_field.js", "my_module/static/src/field.js"),
+    "my_module/static/src/field.js",
 ],
```

## PTX-J402: An asset is never loaded

The file or bundle you add to is gone from core. Move your files to the bundle
that replaced it, or remove the entry. For old QUnit tests, port them to Hoot.

## PTX-R601: A record is gone

Find the record that replaced it and change the external id. If the target has
none, create the record in your module, or drop the reference.

```diff
-<field name="parent_id" ref="other_module.menu_that_moved"/>
+<field name="parent_id" ref="other_module.menu_that_is_there"/>
```

In a view's `groups=`, fix it even though nothing fails: the element is hidden
from everyone.

## PTX-R602: A data file needs demo data

Create the record you need in your own data file, or move your file from `data`
to `demo` in the manifest.

## PTX-X301: Your view change finds nothing to attach to

Odoo refuses the view, and the module does not install. Open the parent view in
the target and pick an element that is there. A field or a `name` lasts longer
than a position.

```diff
-<xpath expr="//group[2]/field[1]" position="after">
+<field name="partner_id" position="after">
     <field name="delivery_note"/>
-</xpath>
+</field>
```

## PTX-X305: A view attribute is no longer allowed

Remove it. In 19.0 search views, `<group>` takes neither `string` nor `expand`.

```diff
-<group expand="0" string="Group By">
+<group>
     <filter name="group_partner" context="{'group_by': 'partner_id'}"/>
 </group>
```

## PTX-X306: A report uses a directive Odoo dropped

The report still prints, without that value. Use `t-out`.

```diff
-<span t-esc="doc.name"/>
+<span t-out="doc.name"/>
```

`t-out` escapes text. For HTML that `t-raw` printed as it was, the value must be
a `Markup` object or an `Html` field.

## PTX-T802: Tests use demo records

Create what the test needs in `setUpClass`: the test then passes with and
without demo data. Running with `--with-demo` also works, but only hides it.

```diff
-cls.user = cls.env.ref("base.user_demo")
+cls.user = new_test_user(cls.env, login="tester", groups="base.group_user")
```

`new_test_user` comes from `odoo.tests`.

## PTX-D901: A stored column or table goes away

Ask one question: does anyone need the values? If the message names a module,
installing it keeps them. If not, copy them in a `pre-migration.py` before Odoo
drops the column, or check that the upgrade scripts you use already do.

```python
def migrate(cr, version):
    cr.execute("ALTER TABLE res_partner ADD COLUMN old_mobile varchar")
    cr.execute("UPDATE res_partner SET old_mobile = mobile")
```

For a field of your own module, found with `--ported`, rename the column
before Odoo sees the new code. Put the script in
`migrations/19.0.1.0.0/pre-migration.py`, with the version of your port: the
name must start with `pre-`, with a hyphen.

```python
def migrate(cr, version):
    cr.execute("ALTER TABLE sale_order RENAME COLUMN x_note TO x_remark")
```

If the values may go, say so in a comment of that script and name the field
there: Pontix then lists it as a note. The script still needs a `migrate`
function, or Odoo stops with an error.

## PTX-D902: Stored rows may hold a dropped choice

Count them on a copy of the database, then map them to a value that is still
allowed.

```sql
SELECT state, count(*) FROM pos_order GROUP BY state;
```

For a choice of your own module, found with `--ported`, map it in a
`pre-migration.py` of the port: Odoo leaves the old value in place.

## PTX-D903: A stored field changes type

Odoo or its upgrade scripts usually convert the column. Check a few rows after
a test upgrade, most of all where text became a choice: a value outside the list
is not converted.

For a field of your own module, found with `--ported`, nobody else converts
it: do it in a `pre-migration.py` of the port.

## PTX-D904: A decimal precision is gone

Use the new name, in fields and in code. With the old one Odoo rounds to two
digits and says nothing.

```diff
-digits="Product Unit of Measure"
+digits="Product Unit"
```

## PTX-D905: A column holds ids of another model

An id means something only next to its model. Before you point the field at
another model, map the old ids in a migration script, or check that the upgrade
scripts did. For a model that was only renamed the ids may still fit: compare a
few rows.

With `--ported`, the old model may still be there and the port simply points
elsewhere. The advice is the same: map the ids before the update, as Odoo
keeps them as they are and stops when one does not exist in the new model.
Copy the links of a `Many2many` to its new relation table.
