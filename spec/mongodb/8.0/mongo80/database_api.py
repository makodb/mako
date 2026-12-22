"""Direct database helpers on a disposable namespace or a private TLS server."""

from . import secure
from .client import Call, ClientHistory, simple_commands
from .model import Model
from .terms import Bag, Contains, DatabaseListing, FreshPassword, Kind, ok, require
from .users import Users


SUITE = "database-api"
DROP = "client.database_drop"
ADD = "client.database_add_user"
REMOVE = "client.database_remove_user"
CLEAR = "client.database_remove_all_users"
LIST = "client.database_user_list"
ACCESS = "client.database_user_denied"
ENUMERATE = "client.enumerate_databases"
NAMES = "client.enumerate_names"
DATABASE = "catalog_native_disposable"
ENUM_DATABASE = "catalog_native_enumerated"
ACCOUNTS = "roles_users_native"
HELPERS = {"createUser": ("mongoc_database_add_user", ADD),
           "dropUser": ("mongoc_database_remove_user", REMOVE),
           "dropAllUsersFromDatabase": ("mongoc_database_remove_all_users", CLEAR),
           "dropDatabase": ("mongoc_database_drop", DROP)}
LEGACY = ("mongoc_client_find_databases", "mongoc_client_get_database_names")
APIS = frozenset((*LEGACY, *(api for api, _ in HELPERS.values())))
RULES = frozenset((LIST, ACCESS, ENUMERATE, NAMES, *(rule for _, rule in HELPERS.values())))


def helper(command, *, denied=False, drop_database=DATABASE):
    name = next(iter(command))
    require(name in HELPERS and (not denied or name == "dropUser"), "direct database helper")
    api, rule = HELPERS[name]
    database = drop_database if name == "dropDatabase" else ACCOUNTS
    request = {"api": api, "database": database, "command": command}
    sensitive = name == "createUser"
    visible = {} if sensitive else Contains(command, ("writeConcern", "readConcern", "$readPreference"))
    event = {"name": name, "database": database, "command": visible}
    fields = {"success": not denied, "events": [event]}
    rules = [rule]
    if not sensitive:
        rules.append("client.monitor")
    if denied:
        rules.append(ACCESS)
        fields["error"] = Contains({"domain": "server", "code": 13, "message": Kind.NONEMPTY})
    return Call(tuple(rules), name, request, Contains(fields, ("reply",) if denied else ("error", "reply")))


def drop_steps(database):
    m = Model("native_database", "items", database)
    lookup = {"listDatabases": 1, "filter": {"name": database}, "nameOnly": True}
    for command in ({"create": m.collection}, lookup, {"dropDatabase": 1}, lookup):
        m.issue(command)
    plan = simple_commands("database_drop", DROP, m.finish().steps)
    before, present, _, absent = plan.steps
    return before, present, helper({"dropDatabase": 1}, drop_database=database), absent


def drop():
    return ClientHistory("driver-database-drop", drop_steps(DATABASE))


def listing(present, names_only):
    values = DatabaseListing(ENUM_DATABASE, present, names_only)
    command = {"listDatabases": 1}
    if names_only:
        command["nameOnly"] = True
    absent = ("filter", "comment") + (() if names_only else ("nameOnly",))
    event = {"name": "listDatabases", "database": "admin", "command": Contains(command, absent)}
    key = "names" if names_only else "rows"
    fields = {"success": True, "events": [event], key: values}
    request = {"api": LEGACY[int(names_only)], "collection": "items"}
    return Call((NAMES if names_only else ENUMERATE, "client.monitor"), "listDatabases", request,
                Contains(fields, ("error", "reply")))


def enumerate_databases():
    create, before, remove, after = drop_steps(ENUM_DATABASE)
    steps = (create, before, listing(True, False), listing(True, True),
             remove, after, listing(False, True), listing(False, False))
    return ClientHistory("driver-database-enumerate", steps)


def users():
    app = secure.Access()
    app.accounts = catalog = Users("native")
    require(catalog.database == ACCOUNTS, "fixed private account database")
    roles = catalog.roles
    app.bootstrap()
    app.administer(roles.write, "createRole", "inspect", roles=[], privileges=[roles.resource("reports", "find")])

    def add(name, *, granted=None, custom=None):
        require(app.principal == secure.ADMIN, "test administrator")
        options = {}
        if granted is not None:
            options["roles"] = granted
        if custom is not None:
            options["customData"] = custom
        # This helper cannot request a specific set of mechanisms. Model
        # the public metadata and use SHA-256 for the test login only.
        catalog.create(name, **options)
        app.record(helper({"createUser": name, "pwd": FreshPassword(), **options}))

    def inspect():
        require(app.principal == secure.ADMIN, "test administrator")
        rows = []
        for name, account in catalog.catalog.items():
            fields = {**catalog.ref(name), "roles": Bag([roles.ref(k) for k in sorted(account.roles)])}
            if account.custom:
                fields["customData"] = account.custom
            rows.append(Contains(fields, ("credentials", "pwd")))
        app.send(LIST, ACCOUNTS, {"usersInfo": 1, "showCredentials": False, "showCustomData": True},
                 ok(users=Bag(rows)))

    add("idle")
    add("auditor", granted=[roles.ref("inspect")], custom={"project": "lake", "level": 2})
    inspect()
    app.connect("auditor")
    app.record(helper({"dropUser": "idle"}, denied=True))
    app.connect(secure.ADMIN)
    inspect()
    catalog.write("dropUser", "idle")
    app.record(helper({"dropUser": "idle"}))
    inspect()
    add("reserve", granted=[])
    inspect()
    catalog.write("dropAllUsersFromDatabase", 1)
    app.record(helper({"dropAllUsersFromDatabase": 1}))
    inspect()
    # The account administrator belongs to a different database.
    app.connect(secure.ADMIN)
    return ClientHistory("driver-database-accounts", tuple(app.calls), "secure")


def histories():
    return drop(), enumerate_databases(), users()


def authorized(plan):
    if not (plan.name in ("driver-database-drop", "driver-database-accounts", "driver-database-enumerate")
            or any(s.request.get("api") in APIS or RULES.intersection(s.rules) for s in plan.steps)):
        return False
    if plan not in histories():
        raise ValueError("unreviewed database helper program")
    return True
