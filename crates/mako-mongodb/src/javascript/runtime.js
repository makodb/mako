// Installed once in a fresh interpreter for each command using JavaScript.
// Only this closure can access the transport arrays or compiled function cache.
(() => {
    "use strict";

    // Synchronous waits cannot observe the command's cancellation token.
    delete globalThis.Atomics;
    delete globalThis.SharedArrayBuffer;
    const root = globalThis, apply = Reflect.apply, define = Object.defineProperty, keys = Object.keys;
    const array = Array.isArray, detach = Object.setPrototypeOf;
    const NativeDate = Date, NativeRegExp = RegExp, NativeError = Error;
    const FunctionBody = Function, source = Function.prototype.toString;
    const text = String, trim = String.prototype.trim, number = Number;
    const special = new WeakMap();
    const remember = special.set.bind(special), lookup = special.get.bind(special);
    const cache = new Map();
    const compiled = cache.get.bind(cache), save = cache.set.bind(cache);

    function property(target, name, value, enumerable = true) {
        define(target, name, {__proto__: null, writable: true, configurable: true, enumerable, value});
    }

    function tagged(value, name, data) {
        property(value, Symbol.toStringTag, name, false);
        if (data) remember(value, data);
        return value;
    }

    function NumberInt(value = 0) {
        if (!new.target) return new NumberInt(value);
        tagged(this, "NumberInt", ["int", number(value) | 0]);
    }
    function NumberLong(value = 0) {
        if (!new.target) return new NumberLong(value);
        tagged(this, "NumberLong", ["long", text(BigInt(value))]);
    }
    function NumberDecimal(value = 0) {
        if (!new.target) return new NumberDecimal(value);
        tagged(this, "NumberDecimal", ["decimal", text(value)]);
    }
    for (const type of [NumberInt, NumberLong, NumberDecimal]) {
        type.prototype.toNumber = type.prototype.valueOf = function() {
            return number(lookup(this)[1]);
        };
        type.prototype.toString = function() {
            const value = lookup(this)[1];
            const quoted = type === NumberDecimal || type === NumberLong && Math.abs(number(value)) >= 2147483648;
            return type.name + "(" + (quoted ? '"' + value + '"' : value) + ")";
        };
    }

    function ObjectId(hex) {
        if (!new.target) return new ObjectId(hex);
        hex = text(hex).toLowerCase();
        if (!/^[a-f0-9]{24}$/.test(hex)) throw new NativeError("Invalid ObjectId");
        tagged(this, "ObjectId", ["oid", hex]);
    }
    ObjectId.prototype.toString = function() { return 'ObjectId("' + lookup(this)[1] + '")'; };
    ObjectId.prototype.toHexString = ObjectId.prototype.valueOf = function() { return lookup(this)[1]; };
    ObjectId.prototype.equals = function(other) { return this.valueOf() === other.valueOf(); };
    ObjectId.prototype.getTimestamp = function() {
        return new NativeDate(parseInt(this.valueOf().slice(0, 8), 16) * 1000);
    };
    function Timestamp(t = 0, i = 0) {
        if (!new.target) return new Timestamp(t, i);
        tagged(this, "Timestamp", ["timestamp", number(t) >>> 0, number(i) >>> 0]);
    }
    Timestamp.prototype.getTime = function() { return lookup(this)[1]; };
    Timestamp.prototype.getInc = function() { return lookup(this)[2]; };
    Timestamp.prototype.toString = function() { return "Timestamp(" + this.getTime() + ", " + this.getInc() + ")"; };

    function BinData(type, b64) {
        if (!new.target) return new BinData(type, b64);
        tagged(this, "BinData", ["binary", number(type), text(b64)]);
    }
    BinData.prototype.subtype = function() { return lookup(this)[1]; };
    BinData.prototype.base64 = function() { return lookup(this)[2]; };
    BinData.prototype.toString = function() { return 'BinData(' + this.subtype() + ',"' + this.base64() + '")'; };
    function HexData(type, hex) {
        const digits = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        if (hex.length % 2 || /[^A-Fa-f0-9]/.test(hex)) throw new NativeError("Invalid hex data");
        let s = "";
        for (let i = 0; i < hex.length; i += 6) {
            const count = Math.min(6, hex.length - i);
            const n = parseInt(hex.slice(i, i + count), 16) << ((6 - count) * 4);
            s += digits[n >> 18] + digits[(n >> 12) & 63] +
                (count > 2 ? digits[(n >> 6) & 63] : "=") + (count > 4 ? digits[n & 63] : "=");
        }
        return new BinData(type, s);
    }
    function UUID(hex) { return HexData(4, hex.replace(/-/g, "")); }
    function ISODate(s) { return s === undefined ? new NativeDate() : new NativeDate(s); }
    function sentinel(name, tag) {
        function key() { return key; }
        key.toString = Object.prototype.toString;
        return tagged(key, name, [tag]);
    }
    const MinKey = sentinel("MinKey", "min"), MaxKey = sentinel("MaxKey", "max");
    function assert(condition, reason) {
        if (!condition) throw new NativeError(reason === undefined ? "assert failed" : reason);
    }
    assert.eq = (a, b, reason) => assert(a == b, reason);
    assert.neq = (a, b, reason) => assert(a != b, reason);
    Array.sum = xs => xs.length ? xs.reduce((total, x) => total + x) : null;
    Array.avg = xs => xs.length ? Array.sum(xs) / xs.length : null;
    Object.assign(globalThis, {NumberLong, NumberInt, NumberDecimal, ObjectId, Timestamp, BinData,
        HexData, UUID, ISODate, MinKey, MaxKey, assert,
        print() {}, printjson() {}, tojson: JSON.stringify, tojsononeline: JSON.stringify});

    const native = new WeakMap();
    const rememberObject = native.set.bind(native), original = native.get.bind(native);
    const Wrapper = Proxy, get = Reflect.get, set = Reflect.set, remove = Reflect.deleteProperty;
    const ownKeys = Reflect.ownKeys, defineField = Reflect.defineProperty, has = Object.hasOwn;

    // The reference returns a pristine BSON document verbatim. Reading a
    // mutable child or changing a property forces serialization through JS.
    // During that traversal existing int32 fields keep their original width.
    function document(value) {
        const target = tagged({}, "BSON");
        const fields = {__proto__: null};
        for (let i = 1; i < value.length; i += 2) {
            const key = value[i], child = value[i+1];
            property(target, key, decode(child));
            fields[key] = array(child) && child[0] === "int";
        }
        const metadata = {raw: value, fields};
        const handler = {
            __proto__: null,
            get(object, key, receiver) {
                const result = get(object, key, receiver);
                if (result !== null && typeof result === "object") metadata.raw = null;
                return result;
            },
            set(object, key, newValue, receiver) {
                metadata.raw = null;
                return set(object, key, newValue, receiver);
            },
            defineProperty(object, key, descriptor) {
                metadata.raw = null;
                return defineField(object, key, descriptor);
            },
            deleteProperty(object, key) {
                metadata.raw = null;
                return remove(object, key);
            },
            ownKeys(object) {
                metadata.raw = null;
                // BSON keeps the original field order after delete and reassign.
                const order = detach([], null), current = ownKeys(object);
                for (let i = 1; i < value.length; i += 2) {
                    if (has(object, value[i])) order[order.length] = value[i];
                }
                for (let i = 0; i < current.length; i++) {
                    if (!has(fields, current[i])) order[order.length] = current[i];
                }
                return order;
            }
        };
        const result = new Wrapper(target, handler);
        rememberObject(result, metadata);
        return result;
    }

    function decode(value) {
        if (!array(value)) return value;
        switch (value[0]) {
            case "array": {
                const result = [];
                for (let i = 1; i < value.length; i++) property(result, i - 1, decode(value[i]));
                return result;
            }
            case "object": return document(value);
            case "int": return value[1];
            case "long": return NumberLong(value[1]);
            case "decimal": return NumberDecimal(value[1]);
            case "oid": return ObjectId(value[1]);
            case "binary": return BinData(value[1], value[2]);
            case "timestamp": return Timestamp(value[1], value[2]);
            case "min": return MinKey;
            case "max": return MaxKey;
            case "date": return new NativeDate(value[1]);
            case "regex": {
                const rx = new NativeRegExp(value[1], value[2].replace(/[^ims]/g, ""));
                remember(rx, value);
                return rx;
            }
            case "code": {
                // Stored code is data until the query explicitly calls it.
                const body = value[1];
                function callable(...args) { return apply(compile(body), this, args); }
                property(callable, "toString", () => body, false);
                remember(callable, value);
                return callable;
            }
        }
    }

    const tooDeep = {}, tooLarge = {}, unsupported = {};
    let nodes;
    function encode(value, depth = 0) {
        if (++nodes > 1000000) throw tooLarge;
        if (depth > 150) throw tooDeep;
        if (value == null) return null;
        switch (typeof value) {
            case "number": case "string": case "boolean": return value;
            case "bigint": case "symbol": throw unsupported;
        }
        const saved = lookup(value);
        if (saved) return saved;
        if (typeof value === "function") return ["code", apply(source, value, [])];
        if (value instanceof NativeDate) return ["date", number(value)];
        if (value instanceof NativeRegExp) {
            const flags = value.flags.replace(/[^im]/g, "");
            return ["regex", value.source + (flags ? "/" : ""), flags];
        }
        const bson = original(value);
        if (depth === 0 && bson && bson.raw) return bson.raw;
        const list = array(value);
        const packed = detach([list ? "array" : "object"], null);
        const fields = keys(value);
        for (let i = 0; i < fields.length; i++) {
            const key = fields[i];
            if (!list) packed[packed.length] = key;
            const child = value[key];
            packed[packed.length] = bson && bson.fields[key] && typeof child === "number" && child === (child | 0)
                ? ["int", child | 0] : encode(child, depth + 1);
        }
        return packed;
    }

    function compile(body) {
        const hit = compiled(body);
        if (hit) return hit;
        const code = apply(trim, body, []).replace(/;+\s*$/, "");
        if (!code) throw new TypeError('can\'t access property "type", parseTree.body[lastStatement] is undefined');
        let fn;
        // A function declaration supplies the callable. Other snippets
        // implicitly return their final expression, including arrow literals.
        if (/^function\b/.test(code)) {
            fn = FunctionBody("return (" + code + "\n)")();
            if (typeof fn !== "function") throw new TypeError("expected a function");
        } else {
            try {
                fn = FunctionBody("return (" + code + "\n)");
            } catch (error) {
                const end = code.lastIndexOf(";") + 1;
                try {
                    fn = FunctionBody(code.slice(0, end) + "\nreturn (" + code.slice(end) + "\n)");
                } catch (_) {
                    fn = FunctionBody(code);
                }
            }
        }
        save(body, fn);
        return fn;
    }

    function report(error, body, accumulatorArity) {
        if (error === tooDeep) return [17279, ""];
        if (error === tooLarge) return [10334, ""];
        if (error === unsupported) return [2, "unable to get type"];
        if (!(error instanceof NativeError)) return [8, "uncaught exception: " + text(error)];
        let reason = text(error);
        if (error.name === "SyntaxError") {
            if (/expecting ';'|expecting '\)'|unexpected identifier/.test(reason))
                reason = "SyntaxError: unexpected token: identifier";
        }
        // Error columns refer to the statement in the wrapped function. For
        // an explicit throw, the constructor expression supplies the location.
        if (!/^\s*function\b/.test(body)) {
            const code = body.replace(/;+\s*$/, "");
            const start = code.lastIndexOf(";") + 1;
            const last = code.slice(start);
            body = "function() { " + code.slice(0, start) + (/^\s*(return|throw)\b/.test(last)
                ? last : last.replace(/^(\s*)/, "$1return "));
        }
        const missing = /^ReferenceError: (.+) is not defined$/.exec(reason);
        let index = -1;
        if (missing) {
            index = body.indexOf(missing[1], body.indexOf("{") + 1);
            if (index >= 0) {
                const statement = /\breturn\s+$/.exec(body.slice(0, index));
                if (statement) index = statement.index;
            }
        } else if (error.name !== "SyntaxError") {
            index = body.indexOf("new " + error.name);
        }
        if (index >= 0) {
            const lines = body.slice(0, index).split("\n");
            const column = lines[lines.length - 1].length + (lines.length === 1 ? 2 : 1);
            reason += " :\n@:" + lines.length + ":" + column + "\n";
            if (accumulatorArity !== undefined) {
                // MongoDB 8.0.38 exposes the caller in its internal batch
                // function. It specializes one, two and three input arguments.
                const caller = accumulatorArity === 1 ? 185 : accumulatorArity === 2 ? 244 :
                    accumulatorArity === 3 ? 313 : 393;
                reason += "@:1:" + caller + "\n";
            }
        }
        return [139, reason];
    }

    const invalidEmit = {};
    function mapped(fn, receiver, body) {
        const entries = detach(["array"], null);
        let active = true;
        nodes = 0;
        property(root, "emit", function(key, value) {
            if (!active || arguments.length !== 2) throw invalidEmit;
            // Snapshot values here. Scripts can reuse and mutate their
            // objects between emissions, even within a single source row.
            entries[entries.length] = ["object", "k", encode(key), "v", encode(value)];
        });
        try {
            apply(fn, decode(receiver), []);
            return [0, entries];
        } catch (error) {
            if (error !== invalidEmit) throw error;
            const lines = body.slice(0, body.indexOf("emit(") + 4).split("\n");
            const column = lines[lines.length - 1].length + (lines.length === 1 ? 2 : 1);
            return [31220, "emit takes 2 args :\n@:" + lines.length + ":" + column + "\n"];
        } finally {
            active = false;
            remove(root, "emit");
        }
    }

    return function(mode, body, args, receiver, globals) {
        let accumulatorArity;
        try {
            if (globals) {
                for (let i = 1; i < globals.length; i += 2)
                    property(root, globals[i], decode(globals[i+1]));
            }
            const fn = compile(body);
            if (mode === "compile") return [0, null];
            if (mode === "emit") return mapped(fn, receiver, body);
            if (mode === "where") {
                property(globalThis, "obj", decode(receiver));
                property(globalThis, "fullObject", true);
                return [0, !!apply(fn, decode(receiver), [])];
            }
            let result;
            if (mode === "accumulate" || mode === "merge") {
                const batch = decode(args);
                result = batch[0];
                for (let i = 1; i < batch.length; i++) {
                    if (mode === "accumulate") accumulatorArity = batch[i].length;
                    const values = mode === "merge" ? [result, batch[i]] : [result, ...batch[i]];
                    result = apply(fn, decode(receiver), values);
                }
                accumulatorArity = undefined;
            } else {
                result = apply(fn, decode(receiver), decode(args));
            }
            nodes = 0;
            return [0, encode(result)];
        } catch (error) {
            return report(error, body, accumulatorArity);
        }
    };
})()
