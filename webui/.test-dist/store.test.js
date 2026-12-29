var __create = Object.create;
var __defProp = Object.defineProperty;
var __getOwnPropDesc = Object.getOwnPropertyDescriptor;
var __getOwnPropNames = Object.getOwnPropertyNames;
var __getProtoOf = Object.getPrototypeOf;
var __hasOwnProp = Object.prototype.hasOwnProperty;
var __esm = (fn, res) => function __init() {
  return fn && (res = (0, fn[__getOwnPropNames(fn)[0]])(fn = 0)), res;
};
var __commonJS = (cb, mod) => function __require() {
  return mod || (0, cb[__getOwnPropNames(cb)[0]])((mod = { exports: {} }).exports, mod), mod.exports;
};
var __export = (target, all) => {
  for (var name in all)
    __defProp(target, name, { get: all[name], enumerable: true });
};
var __copyProps = (to, from, except, desc) => {
  if (from && typeof from === "object" || typeof from === "function") {
    for (let key of __getOwnPropNames(from))
      if (!__hasOwnProp.call(to, key) && key !== except)
        __defProp(to, key, { get: () => from[key], enumerable: !(desc = __getOwnPropDesc(from, key)) || desc.enumerable });
  }
  return to;
};
var __toESM = (mod, isNodeMode, target) => (target = mod != null ? __create(__getProtoOf(mod)) : {}, __copyProps(
  // If the importer is in node compatibility mode or this is not an ESM
  // file that has been converted to a CommonJS file using a Babel-
  // compatible transform (i.e. "__esModule" has not been set), then set
  // "default" to the CommonJS "module.exports" for node compatibility.
  isNodeMode || !mod || !mod.__esModule ? __defProp(target, "default", { value: mod, enumerable: true }) : target,
  mod
));

// node_modules/zustand/esm/vanilla.mjs
var createStoreImpl, createStore;
var init_vanilla = __esm({
  "node_modules/zustand/esm/vanilla.mjs"() {
    createStoreImpl = (createState) => {
      let state;
      const listeners = /* @__PURE__ */ new Set();
      const setState = (partial, replace) => {
        const nextState = typeof partial === "function" ? partial(state) : partial;
        if (!Object.is(nextState, state)) {
          const previousState = state;
          state = (replace != null ? replace : typeof nextState !== "object" || nextState === null) ? nextState : Object.assign({}, state, nextState);
          listeners.forEach((listener) => listener(state, previousState));
        }
      };
      const getState = () => state;
      const getInitialState = () => initialState;
      const subscribe = (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      };
      const destroy = () => {
        if ((import.meta.env ? import.meta.env.MODE : void 0) !== "production") {
          console.warn(
            "[DEPRECATED] The `destroy` method will be unsupported in a future version. Instead use unsubscribe function returned by subscribe. Everything will be garbage-collected if store is garbage-collected."
          );
        }
        listeners.clear();
      };
      const api = { setState, getState, getInitialState, subscribe, destroy };
      const initialState = state = createState(setState, getState, api);
      return api;
    };
    createStore = (createState) => createState ? createStoreImpl(createState) : createStoreImpl;
  }
});

// node_modules/react/cjs/react.production.min.js
var require_react_production_min = __commonJS({
  "node_modules/react/cjs/react.production.min.js"(exports) {
    "use strict";
    var l = Symbol.for("react.element");
    var n = Symbol.for("react.portal");
    var p = Symbol.for("react.fragment");
    var q = Symbol.for("react.strict_mode");
    var r = Symbol.for("react.profiler");
    var t = Symbol.for("react.provider");
    var u = Symbol.for("react.context");
    var v = Symbol.for("react.forward_ref");
    var w = Symbol.for("react.suspense");
    var x = Symbol.for("react.memo");
    var y = Symbol.for("react.lazy");
    var z = Symbol.iterator;
    function A(a) {
      if (null === a || "object" !== typeof a) return null;
      a = z && a[z] || a["@@iterator"];
      return "function" === typeof a ? a : null;
    }
    var B = { isMounted: function() {
      return false;
    }, enqueueForceUpdate: function() {
    }, enqueueReplaceState: function() {
    }, enqueueSetState: function() {
    } };
    var C = Object.assign;
    var D = {};
    function E(a, b, e) {
      this.props = a;
      this.context = b;
      this.refs = D;
      this.updater = e || B;
    }
    E.prototype.isReactComponent = {};
    E.prototype.setState = function(a, b) {
      if ("object" !== typeof a && "function" !== typeof a && null != a) throw Error("setState(...): takes an object of state variables to update or a function which returns an object of state variables.");
      this.updater.enqueueSetState(this, a, b, "setState");
    };
    E.prototype.forceUpdate = function(a) {
      this.updater.enqueueForceUpdate(this, a, "forceUpdate");
    };
    function F() {
    }
    F.prototype = E.prototype;
    function G(a, b, e) {
      this.props = a;
      this.context = b;
      this.refs = D;
      this.updater = e || B;
    }
    var H = G.prototype = new F();
    H.constructor = G;
    C(H, E.prototype);
    H.isPureReactComponent = true;
    var I = Array.isArray;
    var J = Object.prototype.hasOwnProperty;
    var K = { current: null };
    var L = { key: true, ref: true, __self: true, __source: true };
    function M(a, b, e) {
      var d, c = {}, k = null, h = null;
      if (null != b) for (d in void 0 !== b.ref && (h = b.ref), void 0 !== b.key && (k = "" + b.key), b) J.call(b, d) && !L.hasOwnProperty(d) && (c[d] = b[d]);
      var g = arguments.length - 2;
      if (1 === g) c.children = e;
      else if (1 < g) {
        for (var f = Array(g), m = 0; m < g; m++) f[m] = arguments[m + 2];
        c.children = f;
      }
      if (a && a.defaultProps) for (d in g = a.defaultProps, g) void 0 === c[d] && (c[d] = g[d]);
      return { $$typeof: l, type: a, key: k, ref: h, props: c, _owner: K.current };
    }
    function N(a, b) {
      return { $$typeof: l, type: a.type, key: b, ref: a.ref, props: a.props, _owner: a._owner };
    }
    function O(a) {
      return "object" === typeof a && null !== a && a.$$typeof === l;
    }
    function escape(a) {
      var b = { "=": "=0", ":": "=2" };
      return "$" + a.replace(/[=:]/g, function(a2) {
        return b[a2];
      });
    }
    var P = /\/+/g;
    function Q(a, b) {
      return "object" === typeof a && null !== a && null != a.key ? escape("" + a.key) : b.toString(36);
    }
    function R(a, b, e, d, c) {
      var k = typeof a;
      if ("undefined" === k || "boolean" === k) a = null;
      var h = false;
      if (null === a) h = true;
      else switch (k) {
        case "string":
        case "number":
          h = true;
          break;
        case "object":
          switch (a.$$typeof) {
            case l:
            case n:
              h = true;
          }
      }
      if (h) return h = a, c = c(h), a = "" === d ? "." + Q(h, 0) : d, I(c) ? (e = "", null != a && (e = a.replace(P, "$&/") + "/"), R(c, b, e, "", function(a2) {
        return a2;
      })) : null != c && (O(c) && (c = N(c, e + (!c.key || h && h.key === c.key ? "" : ("" + c.key).replace(P, "$&/") + "/") + a)), b.push(c)), 1;
      h = 0;
      d = "" === d ? "." : d + ":";
      if (I(a)) for (var g = 0; g < a.length; g++) {
        k = a[g];
        var f = d + Q(k, g);
        h += R(k, b, e, f, c);
      }
      else if (f = A(a), "function" === typeof f) for (a = f.call(a), g = 0; !(k = a.next()).done; ) k = k.value, f = d + Q(k, g++), h += R(k, b, e, f, c);
      else if ("object" === k) throw b = String(a), Error("Objects are not valid as a React child (found: " + ("[object Object]" === b ? "object with keys {" + Object.keys(a).join(", ") + "}" : b) + "). If you meant to render a collection of children, use an array instead.");
      return h;
    }
    function S(a, b, e) {
      if (null == a) return a;
      var d = [], c = 0;
      R(a, d, "", "", function(a2) {
        return b.call(e, a2, c++);
      });
      return d;
    }
    function T(a) {
      if (-1 === a._status) {
        var b = a._result;
        b = b();
        b.then(function(b2) {
          if (0 === a._status || -1 === a._status) a._status = 1, a._result = b2;
        }, function(b2) {
          if (0 === a._status || -1 === a._status) a._status = 2, a._result = b2;
        });
        -1 === a._status && (a._status = 0, a._result = b);
      }
      if (1 === a._status) return a._result.default;
      throw a._result;
    }
    var U = { current: null };
    var V = { transition: null };
    var W = { ReactCurrentDispatcher: U, ReactCurrentBatchConfig: V, ReactCurrentOwner: K };
    function X() {
      throw Error("act(...) is not supported in production builds of React.");
    }
    exports.Children = { map: S, forEach: function(a, b, e) {
      S(a, function() {
        b.apply(this, arguments);
      }, e);
    }, count: function(a) {
      var b = 0;
      S(a, function() {
        b++;
      });
      return b;
    }, toArray: function(a) {
      return S(a, function(a2) {
        return a2;
      }) || [];
    }, only: function(a) {
      if (!O(a)) throw Error("React.Children.only expected to receive a single React element child.");
      return a;
    } };
    exports.Component = E;
    exports.Fragment = p;
    exports.Profiler = r;
    exports.PureComponent = G;
    exports.StrictMode = q;
    exports.Suspense = w;
    exports.__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED = W;
    exports.act = X;
    exports.cloneElement = function(a, b, e) {
      if (null === a || void 0 === a) throw Error("React.cloneElement(...): The argument must be a React element, but you passed " + a + ".");
      var d = C({}, a.props), c = a.key, k = a.ref, h = a._owner;
      if (null != b) {
        void 0 !== b.ref && (k = b.ref, h = K.current);
        void 0 !== b.key && (c = "" + b.key);
        if (a.type && a.type.defaultProps) var g = a.type.defaultProps;
        for (f in b) J.call(b, f) && !L.hasOwnProperty(f) && (d[f] = void 0 === b[f] && void 0 !== g ? g[f] : b[f]);
      }
      var f = arguments.length - 2;
      if (1 === f) d.children = e;
      else if (1 < f) {
        g = Array(f);
        for (var m = 0; m < f; m++) g[m] = arguments[m + 2];
        d.children = g;
      }
      return { $$typeof: l, type: a.type, key: c, ref: k, props: d, _owner: h };
    };
    exports.createContext = function(a) {
      a = { $$typeof: u, _currentValue: a, _currentValue2: a, _threadCount: 0, Provider: null, Consumer: null, _defaultValue: null, _globalName: null };
      a.Provider = { $$typeof: t, _context: a };
      return a.Consumer = a;
    };
    exports.createElement = M;
    exports.createFactory = function(a) {
      var b = M.bind(null, a);
      b.type = a;
      return b;
    };
    exports.createRef = function() {
      return { current: null };
    };
    exports.forwardRef = function(a) {
      return { $$typeof: v, render: a };
    };
    exports.isValidElement = O;
    exports.lazy = function(a) {
      return { $$typeof: y, _payload: { _status: -1, _result: a }, _init: T };
    };
    exports.memo = function(a, b) {
      return { $$typeof: x, type: a, compare: void 0 === b ? null : b };
    };
    exports.startTransition = function(a) {
      var b = V.transition;
      V.transition = {};
      try {
        a();
      } finally {
        V.transition = b;
      }
    };
    exports.unstable_act = X;
    exports.useCallback = function(a, b) {
      return U.current.useCallback(a, b);
    };
    exports.useContext = function(a) {
      return U.current.useContext(a);
    };
    exports.useDebugValue = function() {
    };
    exports.useDeferredValue = function(a) {
      return U.current.useDeferredValue(a);
    };
    exports.useEffect = function(a, b) {
      return U.current.useEffect(a, b);
    };
    exports.useId = function() {
      return U.current.useId();
    };
    exports.useImperativeHandle = function(a, b, e) {
      return U.current.useImperativeHandle(a, b, e);
    };
    exports.useInsertionEffect = function(a, b) {
      return U.current.useInsertionEffect(a, b);
    };
    exports.useLayoutEffect = function(a, b) {
      return U.current.useLayoutEffect(a, b);
    };
    exports.useMemo = function(a, b) {
      return U.current.useMemo(a, b);
    };
    exports.useReducer = function(a, b, e) {
      return U.current.useReducer(a, b, e);
    };
    exports.useRef = function(a) {
      return U.current.useRef(a);
    };
    exports.useState = function(a) {
      return U.current.useState(a);
    };
    exports.useSyncExternalStore = function(a, b, e) {
      return U.current.useSyncExternalStore(a, b, e);
    };
    exports.useTransition = function() {
      return U.current.useTransition();
    };
    exports.version = "18.3.1";
  }
});

// node_modules/react/cjs/react.development.js
var require_react_development = __commonJS({
  "node_modules/react/cjs/react.development.js"(exports, module) {
    "use strict";
    if (process.env.NODE_ENV !== "production") {
      (function() {
        "use strict";
        if (typeof __REACT_DEVTOOLS_GLOBAL_HOOK__ !== "undefined" && typeof __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStart === "function") {
          __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStart(new Error());
        }
        var ReactVersion = "18.3.1";
        var REACT_ELEMENT_TYPE = Symbol.for("react.element");
        var REACT_PORTAL_TYPE = Symbol.for("react.portal");
        var REACT_FRAGMENT_TYPE = Symbol.for("react.fragment");
        var REACT_STRICT_MODE_TYPE = Symbol.for("react.strict_mode");
        var REACT_PROFILER_TYPE = Symbol.for("react.profiler");
        var REACT_PROVIDER_TYPE = Symbol.for("react.provider");
        var REACT_CONTEXT_TYPE = Symbol.for("react.context");
        var REACT_FORWARD_REF_TYPE = Symbol.for("react.forward_ref");
        var REACT_SUSPENSE_TYPE = Symbol.for("react.suspense");
        var REACT_SUSPENSE_LIST_TYPE = Symbol.for("react.suspense_list");
        var REACT_MEMO_TYPE = Symbol.for("react.memo");
        var REACT_LAZY_TYPE = Symbol.for("react.lazy");
        var REACT_OFFSCREEN_TYPE = Symbol.for("react.offscreen");
        var MAYBE_ITERATOR_SYMBOL = Symbol.iterator;
        var FAUX_ITERATOR_SYMBOL = "@@iterator";
        function getIteratorFn(maybeIterable) {
          if (maybeIterable === null || typeof maybeIterable !== "object") {
            return null;
          }
          var maybeIterator = MAYBE_ITERATOR_SYMBOL && maybeIterable[MAYBE_ITERATOR_SYMBOL] || maybeIterable[FAUX_ITERATOR_SYMBOL];
          if (typeof maybeIterator === "function") {
            return maybeIterator;
          }
          return null;
        }
        var ReactCurrentDispatcher = {
          /**
           * @internal
           * @type {ReactComponent}
           */
          current: null
        };
        var ReactCurrentBatchConfig = {
          transition: null
        };
        var ReactCurrentActQueue = {
          current: null,
          // Used to reproduce behavior of `batchedUpdates` in legacy mode.
          isBatchingLegacy: false,
          didScheduleLegacyUpdate: false
        };
        var ReactCurrentOwner = {
          /**
           * @internal
           * @type {ReactComponent}
           */
          current: null
        };
        var ReactDebugCurrentFrame = {};
        var currentExtraStackFrame = null;
        function setExtraStackFrame(stack) {
          {
            currentExtraStackFrame = stack;
          }
        }
        {
          ReactDebugCurrentFrame.setExtraStackFrame = function(stack) {
            {
              currentExtraStackFrame = stack;
            }
          };
          ReactDebugCurrentFrame.getCurrentStack = null;
          ReactDebugCurrentFrame.getStackAddendum = function() {
            var stack = "";
            if (currentExtraStackFrame) {
              stack += currentExtraStackFrame;
            }
            var impl = ReactDebugCurrentFrame.getCurrentStack;
            if (impl) {
              stack += impl() || "";
            }
            return stack;
          };
        }
        var enableScopeAPI = false;
        var enableCacheElement = false;
        var enableTransitionTracing = false;
        var enableLegacyHidden = false;
        var enableDebugTracing = false;
        var ReactSharedInternals = {
          ReactCurrentDispatcher,
          ReactCurrentBatchConfig,
          ReactCurrentOwner
        };
        {
          ReactSharedInternals.ReactDebugCurrentFrame = ReactDebugCurrentFrame;
          ReactSharedInternals.ReactCurrentActQueue = ReactCurrentActQueue;
        }
        function warn(format) {
          {
            {
              for (var _len = arguments.length, args = new Array(_len > 1 ? _len - 1 : 0), _key = 1; _key < _len; _key++) {
                args[_key - 1] = arguments[_key];
              }
              printWarning("warn", format, args);
            }
          }
        }
        function error(format) {
          {
            {
              for (var _len2 = arguments.length, args = new Array(_len2 > 1 ? _len2 - 1 : 0), _key2 = 1; _key2 < _len2; _key2++) {
                args[_key2 - 1] = arguments[_key2];
              }
              printWarning("error", format, args);
            }
          }
        }
        function printWarning(level, format, args) {
          {
            var ReactDebugCurrentFrame2 = ReactSharedInternals.ReactDebugCurrentFrame;
            var stack = ReactDebugCurrentFrame2.getStackAddendum();
            if (stack !== "") {
              format += "%s";
              args = args.concat([stack]);
            }
            var argsWithFormat = args.map(function(item) {
              return String(item);
            });
            argsWithFormat.unshift("Warning: " + format);
            Function.prototype.apply.call(console[level], console, argsWithFormat);
          }
        }
        var didWarnStateUpdateForUnmountedComponent = {};
        function warnNoop(publicInstance, callerName) {
          {
            var _constructor = publicInstance.constructor;
            var componentName = _constructor && (_constructor.displayName || _constructor.name) || "ReactClass";
            var warningKey = componentName + "." + callerName;
            if (didWarnStateUpdateForUnmountedComponent[warningKey]) {
              return;
            }
            error("Can't call %s on a component that is not yet mounted. This is a no-op, but it might indicate a bug in your application. Instead, assign to `this.state` directly or define a `state = {};` class property with the desired state in the %s component.", callerName, componentName);
            didWarnStateUpdateForUnmountedComponent[warningKey] = true;
          }
        }
        var ReactNoopUpdateQueue = {
          /**
           * Checks whether or not this composite component is mounted.
           * @param {ReactClass} publicInstance The instance we want to test.
           * @return {boolean} True if mounted, false otherwise.
           * @protected
           * @final
           */
          isMounted: function(publicInstance) {
            return false;
          },
          /**
           * Forces an update. This should only be invoked when it is known with
           * certainty that we are **not** in a DOM transaction.
           *
           * You may want to call this when you know that some deeper aspect of the
           * component's state has changed but `setState` was not called.
           *
           * This will not invoke `shouldComponentUpdate`, but it will invoke
           * `componentWillUpdate` and `componentDidUpdate`.
           *
           * @param {ReactClass} publicInstance The instance that should rerender.
           * @param {?function} callback Called after component is updated.
           * @param {?string} callerName name of the calling function in the public API.
           * @internal
           */
          enqueueForceUpdate: function(publicInstance, callback, callerName) {
            warnNoop(publicInstance, "forceUpdate");
          },
          /**
           * Replaces all of the state. Always use this or `setState` to mutate state.
           * You should treat `this.state` as immutable.
           *
           * There is no guarantee that `this.state` will be immediately updated, so
           * accessing `this.state` after calling this method may return the old value.
           *
           * @param {ReactClass} publicInstance The instance that should rerender.
           * @param {object} completeState Next state.
           * @param {?function} callback Called after component is updated.
           * @param {?string} callerName name of the calling function in the public API.
           * @internal
           */
          enqueueReplaceState: function(publicInstance, completeState, callback, callerName) {
            warnNoop(publicInstance, "replaceState");
          },
          /**
           * Sets a subset of the state. This only exists because _pendingState is
           * internal. This provides a merging strategy that is not available to deep
           * properties which is confusing. TODO: Expose pendingState or don't use it
           * during the merge.
           *
           * @param {ReactClass} publicInstance The instance that should rerender.
           * @param {object} partialState Next partial state to be merged with state.
           * @param {?function} callback Called after component is updated.
           * @param {?string} Name of the calling function in the public API.
           * @internal
           */
          enqueueSetState: function(publicInstance, partialState, callback, callerName) {
            warnNoop(publicInstance, "setState");
          }
        };
        var assign = Object.assign;
        var emptyObject = {};
        {
          Object.freeze(emptyObject);
        }
        function Component(props, context, updater) {
          this.props = props;
          this.context = context;
          this.refs = emptyObject;
          this.updater = updater || ReactNoopUpdateQueue;
        }
        Component.prototype.isReactComponent = {};
        Component.prototype.setState = function(partialState, callback) {
          if (typeof partialState !== "object" && typeof partialState !== "function" && partialState != null) {
            throw new Error("setState(...): takes an object of state variables to update or a function which returns an object of state variables.");
          }
          this.updater.enqueueSetState(this, partialState, callback, "setState");
        };
        Component.prototype.forceUpdate = function(callback) {
          this.updater.enqueueForceUpdate(this, callback, "forceUpdate");
        };
        {
          var deprecatedAPIs = {
            isMounted: ["isMounted", "Instead, make sure to clean up subscriptions and pending requests in componentWillUnmount to prevent memory leaks."],
            replaceState: ["replaceState", "Refactor your code to use setState instead (see https://github.com/facebook/react/issues/3236)."]
          };
          var defineDeprecationWarning = function(methodName, info) {
            Object.defineProperty(Component.prototype, methodName, {
              get: function() {
                warn("%s(...) is deprecated in plain JavaScript React classes. %s", info[0], info[1]);
                return void 0;
              }
            });
          };
          for (var fnName in deprecatedAPIs) {
            if (deprecatedAPIs.hasOwnProperty(fnName)) {
              defineDeprecationWarning(fnName, deprecatedAPIs[fnName]);
            }
          }
        }
        function ComponentDummy() {
        }
        ComponentDummy.prototype = Component.prototype;
        function PureComponent(props, context, updater) {
          this.props = props;
          this.context = context;
          this.refs = emptyObject;
          this.updater = updater || ReactNoopUpdateQueue;
        }
        var pureComponentPrototype = PureComponent.prototype = new ComponentDummy();
        pureComponentPrototype.constructor = PureComponent;
        assign(pureComponentPrototype, Component.prototype);
        pureComponentPrototype.isPureReactComponent = true;
        function createRef() {
          var refObject = {
            current: null
          };
          {
            Object.seal(refObject);
          }
          return refObject;
        }
        var isArrayImpl = Array.isArray;
        function isArray(a) {
          return isArrayImpl(a);
        }
        function typeName(value) {
          {
            var hasToStringTag = typeof Symbol === "function" && Symbol.toStringTag;
            var type = hasToStringTag && value[Symbol.toStringTag] || value.constructor.name || "Object";
            return type;
          }
        }
        function willCoercionThrow(value) {
          {
            try {
              testStringCoercion(value);
              return false;
            } catch (e) {
              return true;
            }
          }
        }
        function testStringCoercion(value) {
          return "" + value;
        }
        function checkKeyStringCoercion(value) {
          {
            if (willCoercionThrow(value)) {
              error("The provided key is an unsupported type %s. This value must be coerced to a string before before using it here.", typeName(value));
              return testStringCoercion(value);
            }
          }
        }
        function getWrappedName(outerType, innerType, wrapperName) {
          var displayName = outerType.displayName;
          if (displayName) {
            return displayName;
          }
          var functionName = innerType.displayName || innerType.name || "";
          return functionName !== "" ? wrapperName + "(" + functionName + ")" : wrapperName;
        }
        function getContextName(type) {
          return type.displayName || "Context";
        }
        function getComponentNameFromType(type) {
          if (type == null) {
            return null;
          }
          {
            if (typeof type.tag === "number") {
              error("Received an unexpected object in getComponentNameFromType(). This is likely a bug in React. Please file an issue.");
            }
          }
          if (typeof type === "function") {
            return type.displayName || type.name || null;
          }
          if (typeof type === "string") {
            return type;
          }
          switch (type) {
            case REACT_FRAGMENT_TYPE:
              return "Fragment";
            case REACT_PORTAL_TYPE:
              return "Portal";
            case REACT_PROFILER_TYPE:
              return "Profiler";
            case REACT_STRICT_MODE_TYPE:
              return "StrictMode";
            case REACT_SUSPENSE_TYPE:
              return "Suspense";
            case REACT_SUSPENSE_LIST_TYPE:
              return "SuspenseList";
          }
          if (typeof type === "object") {
            switch (type.$$typeof) {
              case REACT_CONTEXT_TYPE:
                var context = type;
                return getContextName(context) + ".Consumer";
              case REACT_PROVIDER_TYPE:
                var provider = type;
                return getContextName(provider._context) + ".Provider";
              case REACT_FORWARD_REF_TYPE:
                return getWrappedName(type, type.render, "ForwardRef");
              case REACT_MEMO_TYPE:
                var outerName = type.displayName || null;
                if (outerName !== null) {
                  return outerName;
                }
                return getComponentNameFromType(type.type) || "Memo";
              case REACT_LAZY_TYPE: {
                var lazyComponent = type;
                var payload = lazyComponent._payload;
                var init = lazyComponent._init;
                try {
                  return getComponentNameFromType(init(payload));
                } catch (x) {
                  return null;
                }
              }
            }
          }
          return null;
        }
        var hasOwnProperty = Object.prototype.hasOwnProperty;
        var RESERVED_PROPS = {
          key: true,
          ref: true,
          __self: true,
          __source: true
        };
        var specialPropKeyWarningShown, specialPropRefWarningShown, didWarnAboutStringRefs;
        {
          didWarnAboutStringRefs = {};
        }
        function hasValidRef(config) {
          {
            if (hasOwnProperty.call(config, "ref")) {
              var getter = Object.getOwnPropertyDescriptor(config, "ref").get;
              if (getter && getter.isReactWarning) {
                return false;
              }
            }
          }
          return config.ref !== void 0;
        }
        function hasValidKey(config) {
          {
            if (hasOwnProperty.call(config, "key")) {
              var getter = Object.getOwnPropertyDescriptor(config, "key").get;
              if (getter && getter.isReactWarning) {
                return false;
              }
            }
          }
          return config.key !== void 0;
        }
        function defineKeyPropWarningGetter(props, displayName) {
          var warnAboutAccessingKey = function() {
            {
              if (!specialPropKeyWarningShown) {
                specialPropKeyWarningShown = true;
                error("%s: `key` is not a prop. Trying to access it will result in `undefined` being returned. If you need to access the same value within the child component, you should pass it as a different prop. (https://reactjs.org/link/special-props)", displayName);
              }
            }
          };
          warnAboutAccessingKey.isReactWarning = true;
          Object.defineProperty(props, "key", {
            get: warnAboutAccessingKey,
            configurable: true
          });
        }
        function defineRefPropWarningGetter(props, displayName) {
          var warnAboutAccessingRef = function() {
            {
              if (!specialPropRefWarningShown) {
                specialPropRefWarningShown = true;
                error("%s: `ref` is not a prop. Trying to access it will result in `undefined` being returned. If you need to access the same value within the child component, you should pass it as a different prop. (https://reactjs.org/link/special-props)", displayName);
              }
            }
          };
          warnAboutAccessingRef.isReactWarning = true;
          Object.defineProperty(props, "ref", {
            get: warnAboutAccessingRef,
            configurable: true
          });
        }
        function warnIfStringRefCannotBeAutoConverted(config) {
          {
            if (typeof config.ref === "string" && ReactCurrentOwner.current && config.__self && ReactCurrentOwner.current.stateNode !== config.__self) {
              var componentName = getComponentNameFromType(ReactCurrentOwner.current.type);
              if (!didWarnAboutStringRefs[componentName]) {
                error('Component "%s" contains the string ref "%s". Support for string refs will be removed in a future major release. This case cannot be automatically converted to an arrow function. We ask you to manually fix this case by using useRef() or createRef() instead. Learn more about using refs safely here: https://reactjs.org/link/strict-mode-string-ref', componentName, config.ref);
                didWarnAboutStringRefs[componentName] = true;
              }
            }
          }
        }
        var ReactElement = function(type, key, ref, self, source, owner, props) {
          var element = {
            // This tag allows us to uniquely identify this as a React Element
            $$typeof: REACT_ELEMENT_TYPE,
            // Built-in properties that belong on the element
            type,
            key,
            ref,
            props,
            // Record the component responsible for creating this element.
            _owner: owner
          };
          {
            element._store = {};
            Object.defineProperty(element._store, "validated", {
              configurable: false,
              enumerable: false,
              writable: true,
              value: false
            });
            Object.defineProperty(element, "_self", {
              configurable: false,
              enumerable: false,
              writable: false,
              value: self
            });
            Object.defineProperty(element, "_source", {
              configurable: false,
              enumerable: false,
              writable: false,
              value: source
            });
            if (Object.freeze) {
              Object.freeze(element.props);
              Object.freeze(element);
            }
          }
          return element;
        };
        function createElement(type, config, children) {
          var propName;
          var props = {};
          var key = null;
          var ref = null;
          var self = null;
          var source = null;
          if (config != null) {
            if (hasValidRef(config)) {
              ref = config.ref;
              {
                warnIfStringRefCannotBeAutoConverted(config);
              }
            }
            if (hasValidKey(config)) {
              {
                checkKeyStringCoercion(config.key);
              }
              key = "" + config.key;
            }
            self = config.__self === void 0 ? null : config.__self;
            source = config.__source === void 0 ? null : config.__source;
            for (propName in config) {
              if (hasOwnProperty.call(config, propName) && !RESERVED_PROPS.hasOwnProperty(propName)) {
                props[propName] = config[propName];
              }
            }
          }
          var childrenLength = arguments.length - 2;
          if (childrenLength === 1) {
            props.children = children;
          } else if (childrenLength > 1) {
            var childArray = Array(childrenLength);
            for (var i = 0; i < childrenLength; i++) {
              childArray[i] = arguments[i + 2];
            }
            {
              if (Object.freeze) {
                Object.freeze(childArray);
              }
            }
            props.children = childArray;
          }
          if (type && type.defaultProps) {
            var defaultProps = type.defaultProps;
            for (propName in defaultProps) {
              if (props[propName] === void 0) {
                props[propName] = defaultProps[propName];
              }
            }
          }
          {
            if (key || ref) {
              var displayName = typeof type === "function" ? type.displayName || type.name || "Unknown" : type;
              if (key) {
                defineKeyPropWarningGetter(props, displayName);
              }
              if (ref) {
                defineRefPropWarningGetter(props, displayName);
              }
            }
          }
          return ReactElement(type, key, ref, self, source, ReactCurrentOwner.current, props);
        }
        function cloneAndReplaceKey(oldElement, newKey) {
          var newElement = ReactElement(oldElement.type, newKey, oldElement.ref, oldElement._self, oldElement._source, oldElement._owner, oldElement.props);
          return newElement;
        }
        function cloneElement(element, config, children) {
          if (element === null || element === void 0) {
            throw new Error("React.cloneElement(...): The argument must be a React element, but you passed " + element + ".");
          }
          var propName;
          var props = assign({}, element.props);
          var key = element.key;
          var ref = element.ref;
          var self = element._self;
          var source = element._source;
          var owner = element._owner;
          if (config != null) {
            if (hasValidRef(config)) {
              ref = config.ref;
              owner = ReactCurrentOwner.current;
            }
            if (hasValidKey(config)) {
              {
                checkKeyStringCoercion(config.key);
              }
              key = "" + config.key;
            }
            var defaultProps;
            if (element.type && element.type.defaultProps) {
              defaultProps = element.type.defaultProps;
            }
            for (propName in config) {
              if (hasOwnProperty.call(config, propName) && !RESERVED_PROPS.hasOwnProperty(propName)) {
                if (config[propName] === void 0 && defaultProps !== void 0) {
                  props[propName] = defaultProps[propName];
                } else {
                  props[propName] = config[propName];
                }
              }
            }
          }
          var childrenLength = arguments.length - 2;
          if (childrenLength === 1) {
            props.children = children;
          } else if (childrenLength > 1) {
            var childArray = Array(childrenLength);
            for (var i = 0; i < childrenLength; i++) {
              childArray[i] = arguments[i + 2];
            }
            props.children = childArray;
          }
          return ReactElement(element.type, key, ref, self, source, owner, props);
        }
        function isValidElement(object) {
          return typeof object === "object" && object !== null && object.$$typeof === REACT_ELEMENT_TYPE;
        }
        var SEPARATOR = ".";
        var SUBSEPARATOR = ":";
        function escape(key) {
          var escapeRegex = /[=:]/g;
          var escaperLookup = {
            "=": "=0",
            ":": "=2"
          };
          var escapedString = key.replace(escapeRegex, function(match) {
            return escaperLookup[match];
          });
          return "$" + escapedString;
        }
        var didWarnAboutMaps = false;
        var userProvidedKeyEscapeRegex = /\/+/g;
        function escapeUserProvidedKey(text) {
          return text.replace(userProvidedKeyEscapeRegex, "$&/");
        }
        function getElementKey(element, index) {
          if (typeof element === "object" && element !== null && element.key != null) {
            {
              checkKeyStringCoercion(element.key);
            }
            return escape("" + element.key);
          }
          return index.toString(36);
        }
        function mapIntoArray(children, array, escapedPrefix, nameSoFar, callback) {
          var type = typeof children;
          if (type === "undefined" || type === "boolean") {
            children = null;
          }
          var invokeCallback = false;
          if (children === null) {
            invokeCallback = true;
          } else {
            switch (type) {
              case "string":
              case "number":
                invokeCallback = true;
                break;
              case "object":
                switch (children.$$typeof) {
                  case REACT_ELEMENT_TYPE:
                  case REACT_PORTAL_TYPE:
                    invokeCallback = true;
                }
            }
          }
          if (invokeCallback) {
            var _child = children;
            var mappedChild = callback(_child);
            var childKey = nameSoFar === "" ? SEPARATOR + getElementKey(_child, 0) : nameSoFar;
            if (isArray(mappedChild)) {
              var escapedChildKey = "";
              if (childKey != null) {
                escapedChildKey = escapeUserProvidedKey(childKey) + "/";
              }
              mapIntoArray(mappedChild, array, escapedChildKey, "", function(c) {
                return c;
              });
            } else if (mappedChild != null) {
              if (isValidElement(mappedChild)) {
                {
                  if (mappedChild.key && (!_child || _child.key !== mappedChild.key)) {
                    checkKeyStringCoercion(mappedChild.key);
                  }
                }
                mappedChild = cloneAndReplaceKey(
                  mappedChild,
                  // Keep both the (mapped) and old keys if they differ, just as
                  // traverseAllChildren used to do for objects as children
                  escapedPrefix + // $FlowFixMe Flow incorrectly thinks React.Portal doesn't have a key
                  (mappedChild.key && (!_child || _child.key !== mappedChild.key) ? (
                    // $FlowFixMe Flow incorrectly thinks existing element's key can be a number
                    // eslint-disable-next-line react-internal/safe-string-coercion
                    escapeUserProvidedKey("" + mappedChild.key) + "/"
                  ) : "") + childKey
                );
              }
              array.push(mappedChild);
            }
            return 1;
          }
          var child;
          var nextName;
          var subtreeCount = 0;
          var nextNamePrefix = nameSoFar === "" ? SEPARATOR : nameSoFar + SUBSEPARATOR;
          if (isArray(children)) {
            for (var i = 0; i < children.length; i++) {
              child = children[i];
              nextName = nextNamePrefix + getElementKey(child, i);
              subtreeCount += mapIntoArray(child, array, escapedPrefix, nextName, callback);
            }
          } else {
            var iteratorFn = getIteratorFn(children);
            if (typeof iteratorFn === "function") {
              var iterableChildren = children;
              {
                if (iteratorFn === iterableChildren.entries) {
                  if (!didWarnAboutMaps) {
                    warn("Using Maps as children is not supported. Use an array of keyed ReactElements instead.");
                  }
                  didWarnAboutMaps = true;
                }
              }
              var iterator = iteratorFn.call(iterableChildren);
              var step;
              var ii = 0;
              while (!(step = iterator.next()).done) {
                child = step.value;
                nextName = nextNamePrefix + getElementKey(child, ii++);
                subtreeCount += mapIntoArray(child, array, escapedPrefix, nextName, callback);
              }
            } else if (type === "object") {
              var childrenString = String(children);
              throw new Error("Objects are not valid as a React child (found: " + (childrenString === "[object Object]" ? "object with keys {" + Object.keys(children).join(", ") + "}" : childrenString) + "). If you meant to render a collection of children, use an array instead.");
            }
          }
          return subtreeCount;
        }
        function mapChildren(children, func, context) {
          if (children == null) {
            return children;
          }
          var result = [];
          var count = 0;
          mapIntoArray(children, result, "", "", function(child) {
            return func.call(context, child, count++);
          });
          return result;
        }
        function countChildren(children) {
          var n = 0;
          mapChildren(children, function() {
            n++;
          });
          return n;
        }
        function forEachChildren(children, forEachFunc, forEachContext) {
          mapChildren(children, function() {
            forEachFunc.apply(this, arguments);
          }, forEachContext);
        }
        function toArray(children) {
          return mapChildren(children, function(child) {
            return child;
          }) || [];
        }
        function onlyChild(children) {
          if (!isValidElement(children)) {
            throw new Error("React.Children.only expected to receive a single React element child.");
          }
          return children;
        }
        function createContext(defaultValue) {
          var context = {
            $$typeof: REACT_CONTEXT_TYPE,
            // As a workaround to support multiple concurrent renderers, we categorize
            // some renderers as primary and others as secondary. We only expect
            // there to be two concurrent renderers at most: React Native (primary) and
            // Fabric (secondary); React DOM (primary) and React ART (secondary).
            // Secondary renderers store their context values on separate fields.
            _currentValue: defaultValue,
            _currentValue2: defaultValue,
            // Used to track how many concurrent renderers this context currently
            // supports within in a single renderer. Such as parallel server rendering.
            _threadCount: 0,
            // These are circular
            Provider: null,
            Consumer: null,
            // Add these to use same hidden class in VM as ServerContext
            _defaultValue: null,
            _globalName: null
          };
          context.Provider = {
            $$typeof: REACT_PROVIDER_TYPE,
            _context: context
          };
          var hasWarnedAboutUsingNestedContextConsumers = false;
          var hasWarnedAboutUsingConsumerProvider = false;
          var hasWarnedAboutDisplayNameOnConsumer = false;
          {
            var Consumer = {
              $$typeof: REACT_CONTEXT_TYPE,
              _context: context
            };
            Object.defineProperties(Consumer, {
              Provider: {
                get: function() {
                  if (!hasWarnedAboutUsingConsumerProvider) {
                    hasWarnedAboutUsingConsumerProvider = true;
                    error("Rendering <Context.Consumer.Provider> is not supported and will be removed in a future major release. Did you mean to render <Context.Provider> instead?");
                  }
                  return context.Provider;
                },
                set: function(_Provider) {
                  context.Provider = _Provider;
                }
              },
              _currentValue: {
                get: function() {
                  return context._currentValue;
                },
                set: function(_currentValue) {
                  context._currentValue = _currentValue;
                }
              },
              _currentValue2: {
                get: function() {
                  return context._currentValue2;
                },
                set: function(_currentValue2) {
                  context._currentValue2 = _currentValue2;
                }
              },
              _threadCount: {
                get: function() {
                  return context._threadCount;
                },
                set: function(_threadCount) {
                  context._threadCount = _threadCount;
                }
              },
              Consumer: {
                get: function() {
                  if (!hasWarnedAboutUsingNestedContextConsumers) {
                    hasWarnedAboutUsingNestedContextConsumers = true;
                    error("Rendering <Context.Consumer.Consumer> is not supported and will be removed in a future major release. Did you mean to render <Context.Consumer> instead?");
                  }
                  return context.Consumer;
                }
              },
              displayName: {
                get: function() {
                  return context.displayName;
                },
                set: function(displayName) {
                  if (!hasWarnedAboutDisplayNameOnConsumer) {
                    warn("Setting `displayName` on Context.Consumer has no effect. You should set it directly on the context with Context.displayName = '%s'.", displayName);
                    hasWarnedAboutDisplayNameOnConsumer = true;
                  }
                }
              }
            });
            context.Consumer = Consumer;
          }
          {
            context._currentRenderer = null;
            context._currentRenderer2 = null;
          }
          return context;
        }
        var Uninitialized = -1;
        var Pending = 0;
        var Resolved = 1;
        var Rejected = 2;
        function lazyInitializer(payload) {
          if (payload._status === Uninitialized) {
            var ctor = payload._result;
            var thenable = ctor();
            thenable.then(function(moduleObject2) {
              if (payload._status === Pending || payload._status === Uninitialized) {
                var resolved = payload;
                resolved._status = Resolved;
                resolved._result = moduleObject2;
              }
            }, function(error2) {
              if (payload._status === Pending || payload._status === Uninitialized) {
                var rejected = payload;
                rejected._status = Rejected;
                rejected._result = error2;
              }
            });
            if (payload._status === Uninitialized) {
              var pending = payload;
              pending._status = Pending;
              pending._result = thenable;
            }
          }
          if (payload._status === Resolved) {
            var moduleObject = payload._result;
            {
              if (moduleObject === void 0) {
                error("lazy: Expected the result of a dynamic import() call. Instead received: %s\n\nYour code should look like: \n  const MyComponent = lazy(() => import('./MyComponent'))\n\nDid you accidentally put curly braces around the import?", moduleObject);
              }
            }
            {
              if (!("default" in moduleObject)) {
                error("lazy: Expected the result of a dynamic import() call. Instead received: %s\n\nYour code should look like: \n  const MyComponent = lazy(() => import('./MyComponent'))", moduleObject);
              }
            }
            return moduleObject.default;
          } else {
            throw payload._result;
          }
        }
        function lazy(ctor) {
          var payload = {
            // We use these fields to store the result.
            _status: Uninitialized,
            _result: ctor
          };
          var lazyType = {
            $$typeof: REACT_LAZY_TYPE,
            _payload: payload,
            _init: lazyInitializer
          };
          {
            var defaultProps;
            var propTypes;
            Object.defineProperties(lazyType, {
              defaultProps: {
                configurable: true,
                get: function() {
                  return defaultProps;
                },
                set: function(newDefaultProps) {
                  error("React.lazy(...): It is not supported to assign `defaultProps` to a lazy component import. Either specify them where the component is defined, or create a wrapping component around it.");
                  defaultProps = newDefaultProps;
                  Object.defineProperty(lazyType, "defaultProps", {
                    enumerable: true
                  });
                }
              },
              propTypes: {
                configurable: true,
                get: function() {
                  return propTypes;
                },
                set: function(newPropTypes) {
                  error("React.lazy(...): It is not supported to assign `propTypes` to a lazy component import. Either specify them where the component is defined, or create a wrapping component around it.");
                  propTypes = newPropTypes;
                  Object.defineProperty(lazyType, "propTypes", {
                    enumerable: true
                  });
                }
              }
            });
          }
          return lazyType;
        }
        function forwardRef(render) {
          {
            if (render != null && render.$$typeof === REACT_MEMO_TYPE) {
              error("forwardRef requires a render function but received a `memo` component. Instead of forwardRef(memo(...)), use memo(forwardRef(...)).");
            } else if (typeof render !== "function") {
              error("forwardRef requires a render function but was given %s.", render === null ? "null" : typeof render);
            } else {
              if (render.length !== 0 && render.length !== 2) {
                error("forwardRef render functions accept exactly two parameters: props and ref. %s", render.length === 1 ? "Did you forget to use the ref parameter?" : "Any additional parameter will be undefined.");
              }
            }
            if (render != null) {
              if (render.defaultProps != null || render.propTypes != null) {
                error("forwardRef render functions do not support propTypes or defaultProps. Did you accidentally pass a React component?");
              }
            }
          }
          var elementType = {
            $$typeof: REACT_FORWARD_REF_TYPE,
            render
          };
          {
            var ownName;
            Object.defineProperty(elementType, "displayName", {
              enumerable: false,
              configurable: true,
              get: function() {
                return ownName;
              },
              set: function(name) {
                ownName = name;
                if (!render.name && !render.displayName) {
                  render.displayName = name;
                }
              }
            });
          }
          return elementType;
        }
        var REACT_MODULE_REFERENCE;
        {
          REACT_MODULE_REFERENCE = Symbol.for("react.module.reference");
        }
        function isValidElementType(type) {
          if (typeof type === "string" || typeof type === "function") {
            return true;
          }
          if (type === REACT_FRAGMENT_TYPE || type === REACT_PROFILER_TYPE || enableDebugTracing || type === REACT_STRICT_MODE_TYPE || type === REACT_SUSPENSE_TYPE || type === REACT_SUSPENSE_LIST_TYPE || enableLegacyHidden || type === REACT_OFFSCREEN_TYPE || enableScopeAPI || enableCacheElement || enableTransitionTracing) {
            return true;
          }
          if (typeof type === "object" && type !== null) {
            if (type.$$typeof === REACT_LAZY_TYPE || type.$$typeof === REACT_MEMO_TYPE || type.$$typeof === REACT_PROVIDER_TYPE || type.$$typeof === REACT_CONTEXT_TYPE || type.$$typeof === REACT_FORWARD_REF_TYPE || // This needs to include all possible module reference object
            // types supported by any Flight configuration anywhere since
            // we don't know which Flight build this will end up being used
            // with.
            type.$$typeof === REACT_MODULE_REFERENCE || type.getModuleId !== void 0) {
              return true;
            }
          }
          return false;
        }
        function memo(type, compare) {
          {
            if (!isValidElementType(type)) {
              error("memo: The first argument must be a component. Instead received: %s", type === null ? "null" : typeof type);
            }
          }
          var elementType = {
            $$typeof: REACT_MEMO_TYPE,
            type,
            compare: compare === void 0 ? null : compare
          };
          {
            var ownName;
            Object.defineProperty(elementType, "displayName", {
              enumerable: false,
              configurable: true,
              get: function() {
                return ownName;
              },
              set: function(name) {
                ownName = name;
                if (!type.name && !type.displayName) {
                  type.displayName = name;
                }
              }
            });
          }
          return elementType;
        }
        function resolveDispatcher() {
          var dispatcher = ReactCurrentDispatcher.current;
          {
            if (dispatcher === null) {
              error("Invalid hook call. Hooks can only be called inside of the body of a function component. This could happen for one of the following reasons:\n1. You might have mismatching versions of React and the renderer (such as React DOM)\n2. You might be breaking the Rules of Hooks\n3. You might have more than one copy of React in the same app\nSee https://reactjs.org/link/invalid-hook-call for tips about how to debug and fix this problem.");
            }
          }
          return dispatcher;
        }
        function useContext(Context) {
          var dispatcher = resolveDispatcher();
          {
            if (Context._context !== void 0) {
              var realContext = Context._context;
              if (realContext.Consumer === Context) {
                error("Calling useContext(Context.Consumer) is not supported, may cause bugs, and will be removed in a future major release. Did you mean to call useContext(Context) instead?");
              } else if (realContext.Provider === Context) {
                error("Calling useContext(Context.Provider) is not supported. Did you mean to call useContext(Context) instead?");
              }
            }
          }
          return dispatcher.useContext(Context);
        }
        function useState(initialState) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useState(initialState);
        }
        function useReducer(reducer, initialArg, init) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useReducer(reducer, initialArg, init);
        }
        function useRef(initialValue) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useRef(initialValue);
        }
        function useEffect(create2, deps) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useEffect(create2, deps);
        }
        function useInsertionEffect(create2, deps) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useInsertionEffect(create2, deps);
        }
        function useLayoutEffect(create2, deps) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useLayoutEffect(create2, deps);
        }
        function useCallback(callback, deps) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useCallback(callback, deps);
        }
        function useMemo(create2, deps) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useMemo(create2, deps);
        }
        function useImperativeHandle(ref, create2, deps) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useImperativeHandle(ref, create2, deps);
        }
        function useDebugValue2(value, formatterFn) {
          {
            var dispatcher = resolveDispatcher();
            return dispatcher.useDebugValue(value, formatterFn);
          }
        }
        function useTransition() {
          var dispatcher = resolveDispatcher();
          return dispatcher.useTransition();
        }
        function useDeferredValue(value) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useDeferredValue(value);
        }
        function useId() {
          var dispatcher = resolveDispatcher();
          return dispatcher.useId();
        }
        function useSyncExternalStore(subscribe, getSnapshot, getServerSnapshot) {
          var dispatcher = resolveDispatcher();
          return dispatcher.useSyncExternalStore(subscribe, getSnapshot, getServerSnapshot);
        }
        var disabledDepth = 0;
        var prevLog;
        var prevInfo;
        var prevWarn;
        var prevError;
        var prevGroup;
        var prevGroupCollapsed;
        var prevGroupEnd;
        function disabledLog() {
        }
        disabledLog.__reactDisabledLog = true;
        function disableLogs() {
          {
            if (disabledDepth === 0) {
              prevLog = console.log;
              prevInfo = console.info;
              prevWarn = console.warn;
              prevError = console.error;
              prevGroup = console.group;
              prevGroupCollapsed = console.groupCollapsed;
              prevGroupEnd = console.groupEnd;
              var props = {
                configurable: true,
                enumerable: true,
                value: disabledLog,
                writable: true
              };
              Object.defineProperties(console, {
                info: props,
                log: props,
                warn: props,
                error: props,
                group: props,
                groupCollapsed: props,
                groupEnd: props
              });
            }
            disabledDepth++;
          }
        }
        function reenableLogs() {
          {
            disabledDepth--;
            if (disabledDepth === 0) {
              var props = {
                configurable: true,
                enumerable: true,
                writable: true
              };
              Object.defineProperties(console, {
                log: assign({}, props, {
                  value: prevLog
                }),
                info: assign({}, props, {
                  value: prevInfo
                }),
                warn: assign({}, props, {
                  value: prevWarn
                }),
                error: assign({}, props, {
                  value: prevError
                }),
                group: assign({}, props, {
                  value: prevGroup
                }),
                groupCollapsed: assign({}, props, {
                  value: prevGroupCollapsed
                }),
                groupEnd: assign({}, props, {
                  value: prevGroupEnd
                })
              });
            }
            if (disabledDepth < 0) {
              error("disabledDepth fell below zero. This is a bug in React. Please file an issue.");
            }
          }
        }
        var ReactCurrentDispatcher$1 = ReactSharedInternals.ReactCurrentDispatcher;
        var prefix;
        function describeBuiltInComponentFrame(name, source, ownerFn) {
          {
            if (prefix === void 0) {
              try {
                throw Error();
              } catch (x) {
                var match = x.stack.trim().match(/\n( *(at )?)/);
                prefix = match && match[1] || "";
              }
            }
            return "\n" + prefix + name;
          }
        }
        var reentry = false;
        var componentFrameCache;
        {
          var PossiblyWeakMap = typeof WeakMap === "function" ? WeakMap : Map;
          componentFrameCache = new PossiblyWeakMap();
        }
        function describeNativeComponentFrame(fn, construct) {
          if (!fn || reentry) {
            return "";
          }
          {
            var frame = componentFrameCache.get(fn);
            if (frame !== void 0) {
              return frame;
            }
          }
          var control;
          reentry = true;
          var previousPrepareStackTrace = Error.prepareStackTrace;
          Error.prepareStackTrace = void 0;
          var previousDispatcher;
          {
            previousDispatcher = ReactCurrentDispatcher$1.current;
            ReactCurrentDispatcher$1.current = null;
            disableLogs();
          }
          try {
            if (construct) {
              var Fake = function() {
                throw Error();
              };
              Object.defineProperty(Fake.prototype, "props", {
                set: function() {
                  throw Error();
                }
              });
              if (typeof Reflect === "object" && Reflect.construct) {
                try {
                  Reflect.construct(Fake, []);
                } catch (x) {
                  control = x;
                }
                Reflect.construct(fn, [], Fake);
              } else {
                try {
                  Fake.call();
                } catch (x) {
                  control = x;
                }
                fn.call(Fake.prototype);
              }
            } else {
              try {
                throw Error();
              } catch (x) {
                control = x;
              }
              fn();
            }
          } catch (sample) {
            if (sample && control && typeof sample.stack === "string") {
              var sampleLines = sample.stack.split("\n");
              var controlLines = control.stack.split("\n");
              var s = sampleLines.length - 1;
              var c = controlLines.length - 1;
              while (s >= 1 && c >= 0 && sampleLines[s] !== controlLines[c]) {
                c--;
              }
              for (; s >= 1 && c >= 0; s--, c--) {
                if (sampleLines[s] !== controlLines[c]) {
                  if (s !== 1 || c !== 1) {
                    do {
                      s--;
                      c--;
                      if (c < 0 || sampleLines[s] !== controlLines[c]) {
                        var _frame = "\n" + sampleLines[s].replace(" at new ", " at ");
                        if (fn.displayName && _frame.includes("<anonymous>")) {
                          _frame = _frame.replace("<anonymous>", fn.displayName);
                        }
                        {
                          if (typeof fn === "function") {
                            componentFrameCache.set(fn, _frame);
                          }
                        }
                        return _frame;
                      }
                    } while (s >= 1 && c >= 0);
                  }
                  break;
                }
              }
            }
          } finally {
            reentry = false;
            {
              ReactCurrentDispatcher$1.current = previousDispatcher;
              reenableLogs();
            }
            Error.prepareStackTrace = previousPrepareStackTrace;
          }
          var name = fn ? fn.displayName || fn.name : "";
          var syntheticFrame = name ? describeBuiltInComponentFrame(name) : "";
          {
            if (typeof fn === "function") {
              componentFrameCache.set(fn, syntheticFrame);
            }
          }
          return syntheticFrame;
        }
        function describeFunctionComponentFrame(fn, source, ownerFn) {
          {
            return describeNativeComponentFrame(fn, false);
          }
        }
        function shouldConstruct(Component2) {
          var prototype = Component2.prototype;
          return !!(prototype && prototype.isReactComponent);
        }
        function describeUnknownElementTypeFrameInDEV(type, source, ownerFn) {
          if (type == null) {
            return "";
          }
          if (typeof type === "function") {
            {
              return describeNativeComponentFrame(type, shouldConstruct(type));
            }
          }
          if (typeof type === "string") {
            return describeBuiltInComponentFrame(type);
          }
          switch (type) {
            case REACT_SUSPENSE_TYPE:
              return describeBuiltInComponentFrame("Suspense");
            case REACT_SUSPENSE_LIST_TYPE:
              return describeBuiltInComponentFrame("SuspenseList");
          }
          if (typeof type === "object") {
            switch (type.$$typeof) {
              case REACT_FORWARD_REF_TYPE:
                return describeFunctionComponentFrame(type.render);
              case REACT_MEMO_TYPE:
                return describeUnknownElementTypeFrameInDEV(type.type, source, ownerFn);
              case REACT_LAZY_TYPE: {
                var lazyComponent = type;
                var payload = lazyComponent._payload;
                var init = lazyComponent._init;
                try {
                  return describeUnknownElementTypeFrameInDEV(init(payload), source, ownerFn);
                } catch (x) {
                }
              }
            }
          }
          return "";
        }
        var loggedTypeFailures = {};
        var ReactDebugCurrentFrame$1 = ReactSharedInternals.ReactDebugCurrentFrame;
        function setCurrentlyValidatingElement(element) {
          {
            if (element) {
              var owner = element._owner;
              var stack = describeUnknownElementTypeFrameInDEV(element.type, element._source, owner ? owner.type : null);
              ReactDebugCurrentFrame$1.setExtraStackFrame(stack);
            } else {
              ReactDebugCurrentFrame$1.setExtraStackFrame(null);
            }
          }
        }
        function checkPropTypes(typeSpecs, values, location, componentName, element) {
          {
            var has = Function.call.bind(hasOwnProperty);
            for (var typeSpecName in typeSpecs) {
              if (has(typeSpecs, typeSpecName)) {
                var error$1 = void 0;
                try {
                  if (typeof typeSpecs[typeSpecName] !== "function") {
                    var err = Error((componentName || "React class") + ": " + location + " type `" + typeSpecName + "` is invalid; it must be a function, usually from the `prop-types` package, but received `" + typeof typeSpecs[typeSpecName] + "`.This often happens because of typos such as `PropTypes.function` instead of `PropTypes.func`.");
                    err.name = "Invariant Violation";
                    throw err;
                  }
                  error$1 = typeSpecs[typeSpecName](values, typeSpecName, componentName, location, null, "SECRET_DO_NOT_PASS_THIS_OR_YOU_WILL_BE_FIRED");
                } catch (ex) {
                  error$1 = ex;
                }
                if (error$1 && !(error$1 instanceof Error)) {
                  setCurrentlyValidatingElement(element);
                  error("%s: type specification of %s `%s` is invalid; the type checker function must return `null` or an `Error` but returned a %s. You may have forgotten to pass an argument to the type checker creator (arrayOf, instanceOf, objectOf, oneOf, oneOfType, and shape all require an argument).", componentName || "React class", location, typeSpecName, typeof error$1);
                  setCurrentlyValidatingElement(null);
                }
                if (error$1 instanceof Error && !(error$1.message in loggedTypeFailures)) {
                  loggedTypeFailures[error$1.message] = true;
                  setCurrentlyValidatingElement(element);
                  error("Failed %s type: %s", location, error$1.message);
                  setCurrentlyValidatingElement(null);
                }
              }
            }
          }
        }
        function setCurrentlyValidatingElement$1(element) {
          {
            if (element) {
              var owner = element._owner;
              var stack = describeUnknownElementTypeFrameInDEV(element.type, element._source, owner ? owner.type : null);
              setExtraStackFrame(stack);
            } else {
              setExtraStackFrame(null);
            }
          }
        }
        var propTypesMisspellWarningShown;
        {
          propTypesMisspellWarningShown = false;
        }
        function getDeclarationErrorAddendum() {
          if (ReactCurrentOwner.current) {
            var name = getComponentNameFromType(ReactCurrentOwner.current.type);
            if (name) {
              return "\n\nCheck the render method of `" + name + "`.";
            }
          }
          return "";
        }
        function getSourceInfoErrorAddendum(source) {
          if (source !== void 0) {
            var fileName = source.fileName.replace(/^.*[\\\/]/, "");
            var lineNumber = source.lineNumber;
            return "\n\nCheck your code at " + fileName + ":" + lineNumber + ".";
          }
          return "";
        }
        function getSourceInfoErrorAddendumForProps(elementProps) {
          if (elementProps !== null && elementProps !== void 0) {
            return getSourceInfoErrorAddendum(elementProps.__source);
          }
          return "";
        }
        var ownerHasKeyUseWarning = {};
        function getCurrentComponentErrorInfo(parentType) {
          var info = getDeclarationErrorAddendum();
          if (!info) {
            var parentName = typeof parentType === "string" ? parentType : parentType.displayName || parentType.name;
            if (parentName) {
              info = "\n\nCheck the top-level render call using <" + parentName + ">.";
            }
          }
          return info;
        }
        function validateExplicitKey(element, parentType) {
          if (!element._store || element._store.validated || element.key != null) {
            return;
          }
          element._store.validated = true;
          var currentComponentErrorInfo = getCurrentComponentErrorInfo(parentType);
          if (ownerHasKeyUseWarning[currentComponentErrorInfo]) {
            return;
          }
          ownerHasKeyUseWarning[currentComponentErrorInfo] = true;
          var childOwner = "";
          if (element && element._owner && element._owner !== ReactCurrentOwner.current) {
            childOwner = " It was passed a child from " + getComponentNameFromType(element._owner.type) + ".";
          }
          {
            setCurrentlyValidatingElement$1(element);
            error('Each child in a list should have a unique "key" prop.%s%s See https://reactjs.org/link/warning-keys for more information.', currentComponentErrorInfo, childOwner);
            setCurrentlyValidatingElement$1(null);
          }
        }
        function validateChildKeys(node, parentType) {
          if (typeof node !== "object") {
            return;
          }
          if (isArray(node)) {
            for (var i = 0; i < node.length; i++) {
              var child = node[i];
              if (isValidElement(child)) {
                validateExplicitKey(child, parentType);
              }
            }
          } else if (isValidElement(node)) {
            if (node._store) {
              node._store.validated = true;
            }
          } else if (node) {
            var iteratorFn = getIteratorFn(node);
            if (typeof iteratorFn === "function") {
              if (iteratorFn !== node.entries) {
                var iterator = iteratorFn.call(node);
                var step;
                while (!(step = iterator.next()).done) {
                  if (isValidElement(step.value)) {
                    validateExplicitKey(step.value, parentType);
                  }
                }
              }
            }
          }
        }
        function validatePropTypes(element) {
          {
            var type = element.type;
            if (type === null || type === void 0 || typeof type === "string") {
              return;
            }
            var propTypes;
            if (typeof type === "function") {
              propTypes = type.propTypes;
            } else if (typeof type === "object" && (type.$$typeof === REACT_FORWARD_REF_TYPE || // Note: Memo only checks outer props here.
            // Inner props are checked in the reconciler.
            type.$$typeof === REACT_MEMO_TYPE)) {
              propTypes = type.propTypes;
            } else {
              return;
            }
            if (propTypes) {
              var name = getComponentNameFromType(type);
              checkPropTypes(propTypes, element.props, "prop", name, element);
            } else if (type.PropTypes !== void 0 && !propTypesMisspellWarningShown) {
              propTypesMisspellWarningShown = true;
              var _name = getComponentNameFromType(type);
              error("Component %s declared `PropTypes` instead of `propTypes`. Did you misspell the property assignment?", _name || "Unknown");
            }
            if (typeof type.getDefaultProps === "function" && !type.getDefaultProps.isReactClassApproved) {
              error("getDefaultProps is only used on classic React.createClass definitions. Use a static property named `defaultProps` instead.");
            }
          }
        }
        function validateFragmentProps(fragment) {
          {
            var keys = Object.keys(fragment.props);
            for (var i = 0; i < keys.length; i++) {
              var key = keys[i];
              if (key !== "children" && key !== "key") {
                setCurrentlyValidatingElement$1(fragment);
                error("Invalid prop `%s` supplied to `React.Fragment`. React.Fragment can only have `key` and `children` props.", key);
                setCurrentlyValidatingElement$1(null);
                break;
              }
            }
            if (fragment.ref !== null) {
              setCurrentlyValidatingElement$1(fragment);
              error("Invalid attribute `ref` supplied to `React.Fragment`.");
              setCurrentlyValidatingElement$1(null);
            }
          }
        }
        function createElementWithValidation(type, props, children) {
          var validType = isValidElementType(type);
          if (!validType) {
            var info = "";
            if (type === void 0 || typeof type === "object" && type !== null && Object.keys(type).length === 0) {
              info += " You likely forgot to export your component from the file it's defined in, or you might have mixed up default and named imports.";
            }
            var sourceInfo = getSourceInfoErrorAddendumForProps(props);
            if (sourceInfo) {
              info += sourceInfo;
            } else {
              info += getDeclarationErrorAddendum();
            }
            var typeString;
            if (type === null) {
              typeString = "null";
            } else if (isArray(type)) {
              typeString = "array";
            } else if (type !== void 0 && type.$$typeof === REACT_ELEMENT_TYPE) {
              typeString = "<" + (getComponentNameFromType(type.type) || "Unknown") + " />";
              info = " Did you accidentally export a JSX literal instead of a component?";
            } else {
              typeString = typeof type;
            }
            {
              error("React.createElement: type is invalid -- expected a string (for built-in components) or a class/function (for composite components) but got: %s.%s", typeString, info);
            }
          }
          var element = createElement.apply(this, arguments);
          if (element == null) {
            return element;
          }
          if (validType) {
            for (var i = 2; i < arguments.length; i++) {
              validateChildKeys(arguments[i], type);
            }
          }
          if (type === REACT_FRAGMENT_TYPE) {
            validateFragmentProps(element);
          } else {
            validatePropTypes(element);
          }
          return element;
        }
        var didWarnAboutDeprecatedCreateFactory = false;
        function createFactoryWithValidation(type) {
          var validatedFactory = createElementWithValidation.bind(null, type);
          validatedFactory.type = type;
          {
            if (!didWarnAboutDeprecatedCreateFactory) {
              didWarnAboutDeprecatedCreateFactory = true;
              warn("React.createFactory() is deprecated and will be removed in a future major release. Consider using JSX or use React.createElement() directly instead.");
            }
            Object.defineProperty(validatedFactory, "type", {
              enumerable: false,
              get: function() {
                warn("Factory.type is deprecated. Access the class directly before passing it to createFactory.");
                Object.defineProperty(this, "type", {
                  value: type
                });
                return type;
              }
            });
          }
          return validatedFactory;
        }
        function cloneElementWithValidation(element, props, children) {
          var newElement = cloneElement.apply(this, arguments);
          for (var i = 2; i < arguments.length; i++) {
            validateChildKeys(arguments[i], newElement.type);
          }
          validatePropTypes(newElement);
          return newElement;
        }
        function startTransition(scope, options) {
          var prevTransition = ReactCurrentBatchConfig.transition;
          ReactCurrentBatchConfig.transition = {};
          var currentTransition = ReactCurrentBatchConfig.transition;
          {
            ReactCurrentBatchConfig.transition._updatedFibers = /* @__PURE__ */ new Set();
          }
          try {
            scope();
          } finally {
            ReactCurrentBatchConfig.transition = prevTransition;
            {
              if (prevTransition === null && currentTransition._updatedFibers) {
                var updatedFibersCount = currentTransition._updatedFibers.size;
                if (updatedFibersCount > 10) {
                  warn("Detected a large number of updates inside startTransition. If this is due to a subscription please re-write it to use React provided hooks. Otherwise concurrent mode guarantees are off the table.");
                }
                currentTransition._updatedFibers.clear();
              }
            }
          }
        }
        var didWarnAboutMessageChannel = false;
        var enqueueTaskImpl = null;
        function enqueueTask(task) {
          if (enqueueTaskImpl === null) {
            try {
              var requireString = ("require" + Math.random()).slice(0, 7);
              var nodeRequire = module && module[requireString];
              enqueueTaskImpl = nodeRequire.call(module, "timers").setImmediate;
            } catch (_err) {
              enqueueTaskImpl = function(callback) {
                {
                  if (didWarnAboutMessageChannel === false) {
                    didWarnAboutMessageChannel = true;
                    if (typeof MessageChannel === "undefined") {
                      error("This browser does not have a MessageChannel implementation, so enqueuing tasks via await act(async () => ...) will fail. Please file an issue at https://github.com/facebook/react/issues if you encounter this warning.");
                    }
                  }
                }
                var channel = new MessageChannel();
                channel.port1.onmessage = callback;
                channel.port2.postMessage(void 0);
              };
            }
          }
          return enqueueTaskImpl(task);
        }
        var actScopeDepth = 0;
        var didWarnNoAwaitAct = false;
        function act(callback) {
          {
            var prevActScopeDepth = actScopeDepth;
            actScopeDepth++;
            if (ReactCurrentActQueue.current === null) {
              ReactCurrentActQueue.current = [];
            }
            var prevIsBatchingLegacy = ReactCurrentActQueue.isBatchingLegacy;
            var result;
            try {
              ReactCurrentActQueue.isBatchingLegacy = true;
              result = callback();
              if (!prevIsBatchingLegacy && ReactCurrentActQueue.didScheduleLegacyUpdate) {
                var queue = ReactCurrentActQueue.current;
                if (queue !== null) {
                  ReactCurrentActQueue.didScheduleLegacyUpdate = false;
                  flushActQueue(queue);
                }
              }
            } catch (error2) {
              popActScope(prevActScopeDepth);
              throw error2;
            } finally {
              ReactCurrentActQueue.isBatchingLegacy = prevIsBatchingLegacy;
            }
            if (result !== null && typeof result === "object" && typeof result.then === "function") {
              var thenableResult = result;
              var wasAwaited = false;
              var thenable = {
                then: function(resolve, reject) {
                  wasAwaited = true;
                  thenableResult.then(function(returnValue2) {
                    popActScope(prevActScopeDepth);
                    if (actScopeDepth === 0) {
                      recursivelyFlushAsyncActWork(returnValue2, resolve, reject);
                    } else {
                      resolve(returnValue2);
                    }
                  }, function(error2) {
                    popActScope(prevActScopeDepth);
                    reject(error2);
                  });
                }
              };
              {
                if (!didWarnNoAwaitAct && typeof Promise !== "undefined") {
                  Promise.resolve().then(function() {
                  }).then(function() {
                    if (!wasAwaited) {
                      didWarnNoAwaitAct = true;
                      error("You called act(async () => ...) without await. This could lead to unexpected testing behaviour, interleaving multiple act calls and mixing their scopes. You should - await act(async () => ...);");
                    }
                  });
                }
              }
              return thenable;
            } else {
              var returnValue = result;
              popActScope(prevActScopeDepth);
              if (actScopeDepth === 0) {
                var _queue = ReactCurrentActQueue.current;
                if (_queue !== null) {
                  flushActQueue(_queue);
                  ReactCurrentActQueue.current = null;
                }
                var _thenable = {
                  then: function(resolve, reject) {
                    if (ReactCurrentActQueue.current === null) {
                      ReactCurrentActQueue.current = [];
                      recursivelyFlushAsyncActWork(returnValue, resolve, reject);
                    } else {
                      resolve(returnValue);
                    }
                  }
                };
                return _thenable;
              } else {
                var _thenable2 = {
                  then: function(resolve, reject) {
                    resolve(returnValue);
                  }
                };
                return _thenable2;
              }
            }
          }
        }
        function popActScope(prevActScopeDepth) {
          {
            if (prevActScopeDepth !== actScopeDepth - 1) {
              error("You seem to have overlapping act() calls, this is not supported. Be sure to await previous act() calls before making a new one. ");
            }
            actScopeDepth = prevActScopeDepth;
          }
        }
        function recursivelyFlushAsyncActWork(returnValue, resolve, reject) {
          {
            var queue = ReactCurrentActQueue.current;
            if (queue !== null) {
              try {
                flushActQueue(queue);
                enqueueTask(function() {
                  if (queue.length === 0) {
                    ReactCurrentActQueue.current = null;
                    resolve(returnValue);
                  } else {
                    recursivelyFlushAsyncActWork(returnValue, resolve, reject);
                  }
                });
              } catch (error2) {
                reject(error2);
              }
            } else {
              resolve(returnValue);
            }
          }
        }
        var isFlushing = false;
        function flushActQueue(queue) {
          {
            if (!isFlushing) {
              isFlushing = true;
              var i = 0;
              try {
                for (; i < queue.length; i++) {
                  var callback = queue[i];
                  do {
                    callback = callback(true);
                  } while (callback !== null);
                }
                queue.length = 0;
              } catch (error2) {
                queue = queue.slice(i + 1);
                throw error2;
              } finally {
                isFlushing = false;
              }
            }
          }
        }
        var createElement$1 = createElementWithValidation;
        var cloneElement$1 = cloneElementWithValidation;
        var createFactory = createFactoryWithValidation;
        var Children = {
          map: mapChildren,
          forEach: forEachChildren,
          count: countChildren,
          toArray,
          only: onlyChild
        };
        exports.Children = Children;
        exports.Component = Component;
        exports.Fragment = REACT_FRAGMENT_TYPE;
        exports.Profiler = REACT_PROFILER_TYPE;
        exports.PureComponent = PureComponent;
        exports.StrictMode = REACT_STRICT_MODE_TYPE;
        exports.Suspense = REACT_SUSPENSE_TYPE;
        exports.__SECRET_INTERNALS_DO_NOT_USE_OR_YOU_WILL_BE_FIRED = ReactSharedInternals;
        exports.act = act;
        exports.cloneElement = cloneElement$1;
        exports.createContext = createContext;
        exports.createElement = createElement$1;
        exports.createFactory = createFactory;
        exports.createRef = createRef;
        exports.forwardRef = forwardRef;
        exports.isValidElement = isValidElement;
        exports.lazy = lazy;
        exports.memo = memo;
        exports.startTransition = startTransition;
        exports.unstable_act = act;
        exports.useCallback = useCallback;
        exports.useContext = useContext;
        exports.useDebugValue = useDebugValue2;
        exports.useDeferredValue = useDeferredValue;
        exports.useEffect = useEffect;
        exports.useId = useId;
        exports.useImperativeHandle = useImperativeHandle;
        exports.useInsertionEffect = useInsertionEffect;
        exports.useLayoutEffect = useLayoutEffect;
        exports.useMemo = useMemo;
        exports.useReducer = useReducer;
        exports.useRef = useRef;
        exports.useState = useState;
        exports.useSyncExternalStore = useSyncExternalStore;
        exports.useTransition = useTransition;
        exports.version = ReactVersion;
        if (typeof __REACT_DEVTOOLS_GLOBAL_HOOK__ !== "undefined" && typeof __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStop === "function") {
          __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStop(new Error());
        }
      })();
    }
  }
});

// node_modules/react/index.js
var require_react = __commonJS({
  "node_modules/react/index.js"(exports, module) {
    "use strict";
    if (process.env.NODE_ENV === "production") {
      module.exports = require_react_production_min();
    } else {
      module.exports = require_react_development();
    }
  }
});

// node_modules/use-sync-external-store/cjs/use-sync-external-store-shim.production.js
var require_use_sync_external_store_shim_production = __commonJS({
  "node_modules/use-sync-external-store/cjs/use-sync-external-store-shim.production.js"(exports) {
    "use strict";
    var React = require_react();
    function is(x, y) {
      return x === y && (0 !== x || 1 / x === 1 / y) || x !== x && y !== y;
    }
    var objectIs = "function" === typeof Object.is ? Object.is : is;
    var useState = React.useState;
    var useEffect = React.useEffect;
    var useLayoutEffect = React.useLayoutEffect;
    var useDebugValue2 = React.useDebugValue;
    function useSyncExternalStore$2(subscribe, getSnapshot) {
      var value = getSnapshot(), _useState = useState({ inst: { value, getSnapshot } }), inst = _useState[0].inst, forceUpdate = _useState[1];
      useLayoutEffect(
        function() {
          inst.value = value;
          inst.getSnapshot = getSnapshot;
          checkIfSnapshotChanged(inst) && forceUpdate({ inst });
        },
        [subscribe, value, getSnapshot]
      );
      useEffect(
        function() {
          checkIfSnapshotChanged(inst) && forceUpdate({ inst });
          return subscribe(function() {
            checkIfSnapshotChanged(inst) && forceUpdate({ inst });
          });
        },
        [subscribe]
      );
      useDebugValue2(value);
      return value;
    }
    function checkIfSnapshotChanged(inst) {
      var latestGetSnapshot = inst.getSnapshot;
      inst = inst.value;
      try {
        var nextValue = latestGetSnapshot();
        return !objectIs(inst, nextValue);
      } catch (error) {
        return true;
      }
    }
    function useSyncExternalStore$1(subscribe, getSnapshot) {
      return getSnapshot();
    }
    var shim = "undefined" === typeof window || "undefined" === typeof window.document || "undefined" === typeof window.document.createElement ? useSyncExternalStore$1 : useSyncExternalStore$2;
    exports.useSyncExternalStore = void 0 !== React.useSyncExternalStore ? React.useSyncExternalStore : shim;
  }
});

// node_modules/use-sync-external-store/cjs/use-sync-external-store-shim.development.js
var require_use_sync_external_store_shim_development = __commonJS({
  "node_modules/use-sync-external-store/cjs/use-sync-external-store-shim.development.js"(exports) {
    "use strict";
    "production" !== process.env.NODE_ENV && (function() {
      function is(x, y) {
        return x === y && (0 !== x || 1 / x === 1 / y) || x !== x && y !== y;
      }
      function useSyncExternalStore$2(subscribe, getSnapshot) {
        didWarnOld18Alpha || void 0 === React.startTransition || (didWarnOld18Alpha = true, console.error(
          "You are using an outdated, pre-release alpha of React 18 that does not support useSyncExternalStore. The use-sync-external-store shim will not work correctly. Upgrade to a newer pre-release."
        ));
        var value = getSnapshot();
        if (!didWarnUncachedGetSnapshot) {
          var cachedValue = getSnapshot();
          objectIs(value, cachedValue) || (console.error(
            "The result of getSnapshot should be cached to avoid an infinite loop"
          ), didWarnUncachedGetSnapshot = true);
        }
        cachedValue = useState({
          inst: { value, getSnapshot }
        });
        var inst = cachedValue[0].inst, forceUpdate = cachedValue[1];
        useLayoutEffect(
          function() {
            inst.value = value;
            inst.getSnapshot = getSnapshot;
            checkIfSnapshotChanged(inst) && forceUpdate({ inst });
          },
          [subscribe, value, getSnapshot]
        );
        useEffect(
          function() {
            checkIfSnapshotChanged(inst) && forceUpdate({ inst });
            return subscribe(function() {
              checkIfSnapshotChanged(inst) && forceUpdate({ inst });
            });
          },
          [subscribe]
        );
        useDebugValue2(value);
        return value;
      }
      function checkIfSnapshotChanged(inst) {
        var latestGetSnapshot = inst.getSnapshot;
        inst = inst.value;
        try {
          var nextValue = latestGetSnapshot();
          return !objectIs(inst, nextValue);
        } catch (error) {
          return true;
        }
      }
      function useSyncExternalStore$1(subscribe, getSnapshot) {
        return getSnapshot();
      }
      "undefined" !== typeof __REACT_DEVTOOLS_GLOBAL_HOOK__ && "function" === typeof __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStart && __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStart(Error());
      var React = require_react(), objectIs = "function" === typeof Object.is ? Object.is : is, useState = React.useState, useEffect = React.useEffect, useLayoutEffect = React.useLayoutEffect, useDebugValue2 = React.useDebugValue, didWarnOld18Alpha = false, didWarnUncachedGetSnapshot = false, shim = "undefined" === typeof window || "undefined" === typeof window.document || "undefined" === typeof window.document.createElement ? useSyncExternalStore$1 : useSyncExternalStore$2;
      exports.useSyncExternalStore = void 0 !== React.useSyncExternalStore ? React.useSyncExternalStore : shim;
      "undefined" !== typeof __REACT_DEVTOOLS_GLOBAL_HOOK__ && "function" === typeof __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStop && __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStop(Error());
    })();
  }
});

// node_modules/use-sync-external-store/shim/index.js
var require_shim = __commonJS({
  "node_modules/use-sync-external-store/shim/index.js"(exports, module) {
    "use strict";
    if (process.env.NODE_ENV === "production") {
      module.exports = require_use_sync_external_store_shim_production();
    } else {
      module.exports = require_use_sync_external_store_shim_development();
    }
  }
});

// node_modules/use-sync-external-store/cjs/use-sync-external-store-shim/with-selector.production.js
var require_with_selector_production = __commonJS({
  "node_modules/use-sync-external-store/cjs/use-sync-external-store-shim/with-selector.production.js"(exports) {
    "use strict";
    var React = require_react();
    var shim = require_shim();
    function is(x, y) {
      return x === y && (0 !== x || 1 / x === 1 / y) || x !== x && y !== y;
    }
    var objectIs = "function" === typeof Object.is ? Object.is : is;
    var useSyncExternalStore = shim.useSyncExternalStore;
    var useRef = React.useRef;
    var useEffect = React.useEffect;
    var useMemo = React.useMemo;
    var useDebugValue2 = React.useDebugValue;
    exports.useSyncExternalStoreWithSelector = function(subscribe, getSnapshot, getServerSnapshot, selector, isEqual) {
      var instRef = useRef(null);
      if (null === instRef.current) {
        var inst = { hasValue: false, value: null };
        instRef.current = inst;
      } else inst = instRef.current;
      instRef = useMemo(
        function() {
          function memoizedSelector(nextSnapshot) {
            if (!hasMemo) {
              hasMemo = true;
              memoizedSnapshot = nextSnapshot;
              nextSnapshot = selector(nextSnapshot);
              if (void 0 !== isEqual && inst.hasValue) {
                var currentSelection = inst.value;
                if (isEqual(currentSelection, nextSnapshot))
                  return memoizedSelection = currentSelection;
              }
              return memoizedSelection = nextSnapshot;
            }
            currentSelection = memoizedSelection;
            if (objectIs(memoizedSnapshot, nextSnapshot)) return currentSelection;
            var nextSelection = selector(nextSnapshot);
            if (void 0 !== isEqual && isEqual(currentSelection, nextSelection))
              return memoizedSnapshot = nextSnapshot, currentSelection;
            memoizedSnapshot = nextSnapshot;
            return memoizedSelection = nextSelection;
          }
          var hasMemo = false, memoizedSnapshot, memoizedSelection, maybeGetServerSnapshot = void 0 === getServerSnapshot ? null : getServerSnapshot;
          return [
            function() {
              return memoizedSelector(getSnapshot());
            },
            null === maybeGetServerSnapshot ? void 0 : function() {
              return memoizedSelector(maybeGetServerSnapshot());
            }
          ];
        },
        [getSnapshot, getServerSnapshot, selector, isEqual]
      );
      var value = useSyncExternalStore(subscribe, instRef[0], instRef[1]);
      useEffect(
        function() {
          inst.hasValue = true;
          inst.value = value;
        },
        [value]
      );
      useDebugValue2(value);
      return value;
    };
  }
});

// node_modules/use-sync-external-store/cjs/use-sync-external-store-shim/with-selector.development.js
var require_with_selector_development = __commonJS({
  "node_modules/use-sync-external-store/cjs/use-sync-external-store-shim/with-selector.development.js"(exports) {
    "use strict";
    "production" !== process.env.NODE_ENV && (function() {
      function is(x, y) {
        return x === y && (0 !== x || 1 / x === 1 / y) || x !== x && y !== y;
      }
      "undefined" !== typeof __REACT_DEVTOOLS_GLOBAL_HOOK__ && "function" === typeof __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStart && __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStart(Error());
      var React = require_react(), shim = require_shim(), objectIs = "function" === typeof Object.is ? Object.is : is, useSyncExternalStore = shim.useSyncExternalStore, useRef = React.useRef, useEffect = React.useEffect, useMemo = React.useMemo, useDebugValue2 = React.useDebugValue;
      exports.useSyncExternalStoreWithSelector = function(subscribe, getSnapshot, getServerSnapshot, selector, isEqual) {
        var instRef = useRef(null);
        if (null === instRef.current) {
          var inst = { hasValue: false, value: null };
          instRef.current = inst;
        } else inst = instRef.current;
        instRef = useMemo(
          function() {
            function memoizedSelector(nextSnapshot) {
              if (!hasMemo) {
                hasMemo = true;
                memoizedSnapshot = nextSnapshot;
                nextSnapshot = selector(nextSnapshot);
                if (void 0 !== isEqual && inst.hasValue) {
                  var currentSelection = inst.value;
                  if (isEqual(currentSelection, nextSnapshot))
                    return memoizedSelection = currentSelection;
                }
                return memoizedSelection = nextSnapshot;
              }
              currentSelection = memoizedSelection;
              if (objectIs(memoizedSnapshot, nextSnapshot))
                return currentSelection;
              var nextSelection = selector(nextSnapshot);
              if (void 0 !== isEqual && isEqual(currentSelection, nextSelection))
                return memoizedSnapshot = nextSnapshot, currentSelection;
              memoizedSnapshot = nextSnapshot;
              return memoizedSelection = nextSelection;
            }
            var hasMemo = false, memoizedSnapshot, memoizedSelection, maybeGetServerSnapshot = void 0 === getServerSnapshot ? null : getServerSnapshot;
            return [
              function() {
                return memoizedSelector(getSnapshot());
              },
              null === maybeGetServerSnapshot ? void 0 : function() {
                return memoizedSelector(maybeGetServerSnapshot());
              }
            ];
          },
          [getSnapshot, getServerSnapshot, selector, isEqual]
        );
        var value = useSyncExternalStore(subscribe, instRef[0], instRef[1]);
        useEffect(
          function() {
            inst.hasValue = true;
            inst.value = value;
          },
          [value]
        );
        useDebugValue2(value);
        return value;
      };
      "undefined" !== typeof __REACT_DEVTOOLS_GLOBAL_HOOK__ && "function" === typeof __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStop && __REACT_DEVTOOLS_GLOBAL_HOOK__.registerInternalModuleStop(Error());
    })();
  }
});

// node_modules/use-sync-external-store/shim/with-selector.js
var require_with_selector = __commonJS({
  "node_modules/use-sync-external-store/shim/with-selector.js"(exports, module) {
    "use strict";
    if (process.env.NODE_ENV === "production") {
      module.exports = require_with_selector_production();
    } else {
      module.exports = require_with_selector_development();
    }
  }
});

// node_modules/zustand/esm/index.mjs
function useStore(api, selector = identity, equalityFn) {
  if ((import.meta.env ? import.meta.env.MODE : void 0) !== "production" && equalityFn && !didWarnAboutEqualityFn) {
    console.warn(
      "[DEPRECATED] Use `createWithEqualityFn` instead of `create` or use `useStoreWithEqualityFn` instead of `useStore`. They can be imported from 'zustand/traditional'. https://github.com/pmndrs/zustand/discussions/1937"
    );
    didWarnAboutEqualityFn = true;
  }
  const slice = useSyncExternalStoreWithSelector(
    api.subscribe,
    api.getState,
    api.getServerState || api.getInitialState,
    selector,
    equalityFn
  );
  useDebugValue(slice);
  return slice;
}
var import_react, import_with_selector, useDebugValue, useSyncExternalStoreWithSelector, didWarnAboutEqualityFn, identity, createImpl, create;
var init_esm = __esm({
  "node_modules/zustand/esm/index.mjs"() {
    init_vanilla();
    init_vanilla();
    import_react = __toESM(require_react(), 1);
    import_with_selector = __toESM(require_with_selector(), 1);
    ({ useDebugValue } = import_react.default);
    ({ useSyncExternalStoreWithSelector } = import_with_selector.default);
    didWarnAboutEqualityFn = false;
    identity = (arg) => arg;
    createImpl = (createState) => {
      if ((import.meta.env ? import.meta.env.MODE : void 0) !== "production" && typeof createState !== "function") {
        console.warn(
          "[DEPRECATED] Passing a vanilla store will be unsupported in a future version. Instead use `import { useStore } from 'zustand'`."
        );
      }
      const api = typeof createState === "function" ? createStore(createState) : createState;
      const useBoundStore = (selector, equalityFn) => useStore(api, selector, equalityFn);
      Object.assign(useBoundStore, api);
      return useBoundStore;
    };
    create = (createState) => createState ? createImpl(createState) : createImpl;
  }
});

// src/lib/notifications.ts
function sendNotification(title, body, options) {
  if (!("Notification" in window)) return;
  if (Notification.permission !== "granted") return;
  if (document.hasFocus()) return;
  try {
    const notification = new Notification(title, {
      body,
      icon: options?.icon || "/icon.svg",
      tag: options?.tag,
      silent: false
    });
    notification.onclick = () => {
      window.focus();
      notification.close();
    };
    setTimeout(() => notification.close(), 8e3);
  } catch {
  }
}
function notifyAlertTriggered(alertName, value) {
  sendNotification(
    "Alert Triggered",
    `${alertName}${value !== void 0 ? ` \u2014 Value: ${value}` : ""}`,
    { tag: `alert-${alertName}` }
  );
}
function notifySystemEvent(title, body, priority) {
  const icon = priority === "Critical" ? "\u{1F6A8}" : priority === "High" ? "\u26A0\uFE0F" : "\u{1F4CB}";
  sendNotification(
    `${icon} ${title}`,
    body,
    { tag: `system-event-${Date.now()}` }
  );
}
var init_notifications = __esm({
  "src/lib/notifications.ts"() {
  }
});

// src/lib/store.ts
var store_exports = {};
__export(store_exports, {
  useAgentStore: () => useAgentStore,
  useChatStore: () => useChatStore,
  useConnectionStore: () => useConnectionStore,
  useReminderAlertsStore: () => useReminderAlertsStore,
  useSidebarStore: () => useSidebarStore,
  useSystemEventsStore: () => useSystemEventsStore,
  useThemeStore: () => useThemeStore
});
function looksLikeBackgroundDeliveryMessage(content) {
  if (!content) return false;
  return content.startsWith("\u23F0") || content.includes("\u63D0\u9192") || content.includes("\u5B9A\u65F6\u4EFB\u52A1") || content.includes("\u6267\u884C\u5931\u8D25") || content.includes("\u65B0\u95FB");
}
function containsToolTraceContent(content) {
  const trimmed = (content || "").trim();
  if (!trimmed) return false;
  const lower = trimmed.toLowerCase();
  return lower.includes("<tool_call") || lower.includes("[tool_call]") || lower.includes("[/tool_call]") || lower.includes("[called:");
}
function isCronBackgroundDelivery(event) {
  return event.background_delivery === true && event.delivery_kind === "cron";
}
function isLikelyCronJobId(id) {
  return /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(id);
}
function isValidReminderSessionId(id) {
  if (!id) return false;
  if (isLikelyCronJobId(id)) return false;
  return id.includes("_") || id.includes(":");
}
function hasNonEmptyToolParams(params) {
  if (params == null) return false;
  if (typeof params === "string") return params.trim().length > 0;
  if (Array.isArray(params)) return params.length > 0;
  if (typeof params === "object") return Object.keys(params).length > 0;
  return true;
}
function buildReminderPreview(content) {
  const raw = (content || "").trim();
  if (!raw) return "\u70B9\u51FB\u67E5\u770B\u63D0\u9192";
  const firstLine = raw.split(/\r?\n/).map((line) => line.trim()).find((line) => line.length > 0);
  const candidate = (firstLine || raw).replace(/\s+/g, " ").trim();
  return candidate.length > 96 ? `${candidate.slice(0, 96).trimEnd()}...` : candidate;
}
function deriveSessionNameFromContent(content) {
  const trimmed = (content || "").trim();
  if (!trimmed) return void 0;
  const name = trimmed.slice(0, 30).trimEnd();
  if (!name) return void 0;
  return trimmed.length > 30 ? `${name}\u2026` : name;
}
function deriveSessionNameFromMessages(messages) {
  const firstUserMessage = messages.find((message) => {
    if (message.role !== "user") return false;
    return !!deriveSessionNameFromContent(message.content);
  });
  return firstUserMessage ? deriveSessionNameFromContent(firstUserMessage.content) : void 0;
}
function isFallbackSessionName(name, sessionIds) {
  if (!name) return true;
  return sessionIds.some((sessionId) => sessionId && name === sessionId);
}
function promoteSession(state, sessionId, name, identity2) {
  const existing = state.sessions.find((s) => s.id === sessionId);
  const next = existing ? { ...existing, ...identity2, name: name || existing.name, updated_at: (/* @__PURE__ */ new Date()).toISOString() } : {
    id: sessionId,
    name: name || sessionId,
    message_count: 0,
    updated_at: (/* @__PURE__ */ new Date()).toISOString(),
    ...identity2
  };
  return [next, ...state.sessions.filter((s) => s.id !== sessionId)];
}
function sessionStorageKey(agentId) {
  return `blockcell_last_session_id:${agentId}`;
}
function nextMsgId() {
  return `msg_${Date.now()}_${++msgCounter}`;
}
function resolveInitialSessionId(agentId) {
  if (typeof window === "undefined") return "";
  const saved = localStorage.getItem(sessionStorageKey(agentId));
  return saved || "";
}
function selectedAgentId() {
  return typeof window === "undefined" ? "default" : localStorage.getItem("blockcell_selected_agent") || "default";
}
function currentEventChatId(state) {
  return currentSessionScope(state)?.chat_id ?? (state.currentSessionId.startsWith("sid~") ? void 0 : state.currentSessionId);
}
function currentSessionScope(state) {
  return state.sessions.find((session) => session.id === state.currentSessionId) ?? (state.currentSessionScope?.id === state.currentSessionId ? state.currentSessionScope : void 0);
}
function eventMatchesCurrentSession(state, event, agentId) {
  const session = currentSessionScope(state);
  return !!event.chat_id && event.chat_id === currentEventChatId(state) && (event.agent_id || "default") === agentId && (!session?.agent_id || session.agent_id === agentId) && (event.channel || "ws") === (session?.channel || "ws") && event.account_id === session?.account_id;
}
function resolveInitialTheme() {
  const saved = localStorage.getItem("blockcell_theme");
  return saved || "dark";
}
function applyThemeClass(theme) {
  const isDark = theme === "dark" || theme === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches;
  document.documentElement.classList.toggle("dark", isDark);
}
function resolveInitialAgentId() {
  if (typeof window === "undefined") return "default";
  return localStorage.getItem("blockcell_selected_agent") || "default";
}
function getPageFromHash() {
  if (typeof window === "undefined") return null;
  const raw = window.location.hash || "";
  const h = raw.startsWith("#") ? raw.slice(1) : raw;
  const page = h.startsWith("/") ? h.slice(1) : h;
  return page || null;
}
function setHashFromPage(page) {
  if (typeof window === "undefined") return;
  const next = `#/${page}`;
  if (window.location.hash !== next) {
    window.location.hash = next;
  }
}
function resolveInitialActivePage() {
  const fromHash = getPageFromHash();
  if (fromHash) return fromHash;
  const saved = localStorage.getItem("blockcell_active_page");
  return saved || "chat";
}
var msgCounter, useChatStore, MAX_SYSTEM_EVENTS, useSystemEventsStore, useReminderAlertsStore, useConnectionStore, _initialTheme, useThemeStore, useAgentStore, useSidebarStore;
var init_store = __esm({
  "src/lib/store.ts"() {
    init_esm();
    init_notifications();
    msgCounter = 0;
    useChatStore = create((set, get) => ({
      sessions: [],
      currentSessionId: resolveInitialSessionId(
        typeof window === "undefined" ? "default" : localStorage.getItem("blockcell_selected_agent") || "default"
      ),
      messages: [],
      isConnected: false,
      isLoading: false,
      pendingFocusSessionId: void 0,
      pendingFocusText: void 0,
      setSessions: (sessions) => set((state) => {
        const current = sessions.find((session) => session.id === state.currentSessionId);
        if (!state.currentSessionId || current) {
          return { sessions, currentSessionScope: current };
        }
        const compatible = sessions.filter((session) => session.legacy_id === state.currentSessionId);
        if (compatible.length !== 1) return { sessions };
        const id = compatible[0].id;
        if (typeof window !== "undefined") localStorage.setItem(sessionStorageKey(selectedAgentId()), id);
        return { sessions, currentSessionId: id, currentSessionScope: compatible[0] };
      }),
      setCurrentSession: (id) => {
        if (typeof window !== "undefined") {
          const agentId = localStorage.getItem("blockcell_selected_agent") || "default";
          if (id) {
            localStorage.setItem(sessionStorageKey(agentId), id);
          } else {
            localStorage.removeItem(sessionStorageKey(agentId));
          }
        }
        set({ currentSessionId: id, currentSessionScope: get().sessions.find((session) => session.id === id), messages: [], isLoading: false });
      },
      getCurrentChatId: () => {
        const state = get();
        const session = currentSessionScope(state);
        if (!session || session.channel !== "ws" || session.account_id || session.agent_id && session.agent_id !== selectedAgentId()) return void 0;
        return session.chat_id;
      },
      setMessages: (messages) => set({ messages }),
      addMessage: (msg) => set((s) => ({ messages: [...s.messages, msg] })),
      updateLastAssistantMessage: (fn) => set((s) => {
        const msgs = [...s.messages];
        for (let i = msgs.length - 1; i >= 0; i--) {
          if (msgs[i].role === "assistant") {
            msgs[i] = fn(msgs[i]);
            break;
          }
        }
        return { messages: msgs };
      }),
      setConnected: (v) => set({ isConnected: v }),
      setLoading: (v) => set({ isLoading: v }),
      setPendingReminderFocus: (sessionId, text) => set({ pendingFocusSessionId: sessionId, pendingFocusText: text }),
      handleWsEvent: (event) => {
        const state = get();
        const agentId = selectedAgentId();
        if (event.type === "message_done" && event.chat_id) {
          if ((event.agent_id || "default") !== agentId || (event.channel || "ws") !== "ws") {
            return;
          }
          if (!eventMatchesCurrentSession(state, event, agentId)) {
            if ((isCronBackgroundDelivery(event) || looksLikeBackgroundDeliveryMessage(event.content)) && isValidReminderSessionId(event.chat_id)) {
              const sessionId = event.session_id || state.sessions.find((session) => session.chat_id === event.chat_id && session.channel === "ws" && (!session.agent_id || session.agent_id === agentId) && session.account_id === event.account_id)?.id;
              if (!sessionId) return;
              set((innerState) => ({ sessions: promoteSession(innerState, sessionId, void 0, {
                channel: "ws",
                chat_id: event.chat_id,
                agent_id: agentId,
                account_id: event.account_id
              }) }));
              useReminderAlertsStore.getState().pushAlert({
                id: `reminder-${event.chat_id}-${Date.now()}`,
                sessionId,
                agentId,
                preview: buildReminderPreview(event.content),
                content: event.content || "\u70B9\u51FB\u67E5\u770B\u63D0\u9192",
                timestamp: Date.now()
              });
            }
            return;
          }
        }
        const chatEventTypes = ["message_done", "token", "tool_call_start", "tool_call_result", "thinking", "stream_reset", "error"];
        if (event.type === "error" && !event.chat_id) {
          useSystemEventsStore.getState().addEvent({
            id: nextMsgId(),
            kind: "notification",
            priority: "Normal",
            title: "Connection error",
            body: event.message || "",
            timestamp: Date.now(),
            agentId: event.agent_id
          });
          return;
        }
        if (chatEventTypes.includes(event.type) && !eventMatchesCurrentSession(state, event, agentId)) {
          return;
        }
        switch (event.type) {
          case "session_bound": {
            if (!event.chat_id || !event.session_id) {
              break;
            }
            if ((event.agent_id || "default") !== agentId || (event.channel || "ws") !== "ws" || event.account_id) {
              break;
            }
            const realId = event.session_id;
            const clientChatId = event.client_chat_id || "";
            set((innerState) => {
              const existingClientSession = clientChatId ? innerState.sessions.find((s) => s.chat_id === clientChatId && s.channel === "ws" && !s.account_id && (!s.agent_id || s.agent_id === agentId)) : void 0;
              const existingRealSession = innerState.sessions.find((s) => s.id === realId);
              const currentScope = currentSessionScope(innerState);
              const shouldSwitchCurrent = currentEventChatId(innerState) === clientChatId && (currentScope?.channel || "ws") === "ws" && !currentScope?.account_id && (!currentScope?.agent_id || currentScope.agent_id === agentId);
              const preferredName = (() => {
                const existingName = existingClientSession?.name || existingRealSession?.name;
                if (!isFallbackSessionName(existingName, [clientChatId, realId, event.chat_id])) {
                  return existingName;
                }
                return shouldSwitchCurrent ? deriveSessionNameFromMessages(innerState.messages) : void 0;
              })();
              const sessionsWithoutClient = innerState.sessions.filter((s) => s.id !== existingClientSession?.id && s.id !== realId);
              const promoted = promoteSession(
                { ...innerState, sessions: sessionsWithoutClient },
                realId,
                preferredName,
                { channel: "ws", chat_id: event.chat_id, agent_id: agentId }
              );
              if (shouldSwitchCurrent && typeof window !== "undefined") {
                localStorage.setItem(sessionStorageKey(agentId), realId);
              }
              return {
                sessions: promoted,
                currentSessionId: shouldSwitchCurrent ? realId : innerState.currentSessionId,
                currentSessionScope: shouldSwitchCurrent ? promoted[0] : innerState.currentSessionScope
              };
            });
            break;
          }
          case "session_renamed": {
            if (event.chat_id && event.name) {
              if ((event.agent_id || "default") !== agentId || (event.channel || "ws") !== "ws") {
                break;
              }
              const sessionId = event.session_id || state.sessions.find((session) => session.chat_id === event.chat_id && session.channel === "ws" && (!session.agent_id || session.agent_id === agentId) && session.account_id === event.account_id)?.id;
              if (!sessionId) break;
              set((state2) => {
                return {
                  sessions: promoteSession(state2, sessionId, event.name)
                };
              });
            }
            break;
          }
          case "message_done": {
            const lastMsg = state.messages[state.messages.length - 1];
            const hasExplicitContent = Object.prototype.hasOwnProperty.call(event, "content");
            const finalContent = hasExplicitContent ? event.content ?? "" : void 0;
            const shouldDropStreamingToolTrace = lastMsg?.role === "assistant" && lastMsg.streaming && containsToolTraceContent(lastMsg.content) && (!finalContent || !finalContent.trim()) && !(event.media && event.media.length > 0);
            const highlight = state.pendingFocusSessionId === state.currentSessionId && !!state.pendingFocusText && (event.content || "").includes(state.pendingFocusText);
            if (shouldDropStreamingToolTrace) {
              set((s) => ({ messages: s.messages.slice(0, -1) }));
            } else if (lastMsg?.role === "assistant" && lastMsg.streaming) {
              state.updateLastAssistantMessage((m) => ({
                ...m,
                content: finalContent ?? m.content,
                streaming: false,
                // message_done 携带 reasoning_content 时更新 reasoning 字段
                reasoning: event.reasoning_content ?? m.reasoning,
                media: event.media && event.media.length > 0 ? [.../* @__PURE__ */ new Set([...m.media || [], ...event.media])] : m.media
              }));
            } else if (lastMsg?.role === "assistant" && !lastMsg.streaming && (lastMsg.content || "") === (event.content || "")) {
              state.updateLastAssistantMessage((m) => ({
                ...m,
                // message_done 携带 reasoning_content 时补入 reasoning 字段
                reasoning: event.reasoning_content ?? m.reasoning,
                media: event.media && event.media.length > 0 ? [.../* @__PURE__ */ new Set([...m.media || [], ...event.media])] : m.media,
                highlight: m.highlight || highlight
              }));
            } else {
              state.addMessage({
                id: nextMsgId(),
                role: "assistant",
                content: event.content || "",
                reasoning: event.reasoning_content || void 0,
                timestamp: Date.now(),
                streaming: false,
                media: event.media && event.media.length > 0 ? event.media : void 0,
                highlight
              });
            }
            if (state.pendingFocusSessionId === state.currentSessionId && state.pendingFocusText && (event.content || "").includes(state.pendingFocusText)) {
              state.setPendingReminderFocus(void 0, void 0);
            }
            set({ isLoading: false });
            break;
          }
          case "token": {
            set((s) => {
              const lastMsg = s.messages[s.messages.length - 1];
              if (lastMsg?.role === "assistant" && lastMsg.streaming) {
                const msgs = [...s.messages];
                for (let i = msgs.length - 1; i >= 0; i--) {
                  if (msgs[i].role === "assistant") {
                    msgs[i] = { ...msgs[i], content: msgs[i].content + (event.delta || "") };
                    break;
                  }
                }
                return { messages: msgs };
              } else {
                return {
                  messages: [...s.messages, {
                    id: nextMsgId(),
                    role: "assistant",
                    content: event.delta || "",
                    timestamp: Date.now(),
                    streaming: true
                  }]
                };
              }
            });
            break;
          }
          case "stream_reset": {
            set((s) => {
              const lastMsg = s.messages[s.messages.length - 1];
              if (lastMsg?.role === "assistant" && lastMsg.streaming) {
                return { messages: s.messages.slice(0, -1) };
              }
              return {};
            });
            break;
          }
          case "thinking": {
            set((s) => {
              const delta = event.content || "";
              if (!delta) return {};
              const lastMsg = s.messages[s.messages.length - 1];
              if (lastMsg?.role === "assistant" && lastMsg.streaming) {
                const msgs = [...s.messages];
                for (let i = msgs.length - 1; i >= 0; i--) {
                  if (msgs[i].role === "assistant") {
                    msgs[i] = { ...msgs[i], reasoning: (msgs[i].reasoning || "") + delta };
                    break;
                  }
                }
                return { messages: msgs };
              }
              return {
                messages: [
                  ...s.messages,
                  {
                    id: nextMsgId(),
                    role: "assistant",
                    content: "",
                    reasoning: delta,
                    timestamp: Date.now(),
                    streaming: true
                  }
                ]
              };
            });
            break;
          }
          case "tool_call_start": {
            const lastMsg = state.messages[state.messages.length - 1];
            const toolCall = {
              id: event.call_id || "",
              tool: event.tool || "",
              params: event.params,
              status: "running"
            };
            if (lastMsg?.role === "assistant") {
              state.updateLastAssistantMessage((m) => ({
                ...m,
                toolCalls: (m.toolCalls || []).some((tc) => tc.id === toolCall.id) ? (m.toolCalls || []).map(
                  (tc) => tc.id === toolCall.id ? {
                    ...tc,
                    tool: toolCall.tool || tc.tool,
                    params: hasNonEmptyToolParams(toolCall.params) ? toolCall.params : tc.params
                  } : tc
                ) : [...m.toolCalls || [], toolCall]
              }));
            } else {
              state.addMessage({
                id: nextMsgId(),
                role: "assistant",
                content: "",
                toolCalls: [toolCall],
                timestamp: Date.now(),
                streaming: true
              });
            }
            break;
          }
          case "tool_call_result": {
            const nextStatus = event.is_error ? "error" : "done";
            state.updateLastAssistantMessage((m) => ({
              ...m,
              toolCalls: (m.toolCalls || []).map(
                (tc) => tc.id === event.call_id ? { ...tc, result: event.result, durationMs: event.duration_ms, status: nextStatus } : tc
              )
            }));
            break;
          }
          case "alert_triggered": {
            notifyAlertTriggered(event.alert_name || "Alert", event.alert_value);
            state.addMessage({
              id: nextMsgId(),
              role: "assistant",
              content: `\u{1F514} Alert triggered: **${event.alert_name || "Unknown"}**${event.alert_value !== void 0 ? ` \u2014 Value: ${event.alert_value}` : ""}`,
              timestamp: Date.now()
            });
            break;
          }
          case "error": {
            state.addMessage({
              id: nextMsgId(),
              role: "assistant",
              content: `\u274C Error: ${event.message}`,
              timestamp: Date.now()
            });
            set({ isLoading: false });
            break;
          }
          case "system_event_notification": {
            const sysStore = useSystemEventsStore.getState();
            sysStore.addEvent({
              id: event.event_id || `evt_${Date.now()}`,
              kind: "notification",
              priority: event.priority || "Normal",
              title: event.title || "System Event",
              body: event.body || "",
              timestamp: Date.now(),
              agentId: event.agent_id
            });
            if (event.priority === "Critical" || event.priority === "High") {
              notifySystemEvent(event.title || "System Event", event.body || "", event.priority);
            }
            break;
          }
          case "system_event_summary": {
            const sysStore2 = useSystemEventsStore.getState();
            const summaryBody = event.compact_text || (event.items || []).map((i) => i.title || i.body).join("\n");
            sysStore2.addEvent({
              id: `summary_${Date.now()}`,
              kind: "summary",
              priority: "Normal",
              title: event.title || "Session Summary",
              body: summaryBody,
              timestamp: Date.now(),
              agentId: event.agent_id,
              items: event.items
            });
            break;
          }
        }
      }
    }));
    MAX_SYSTEM_EVENTS = 100;
    useSystemEventsStore = create((set) => ({
      events: [],
      unreadCount: 0,
      addEvent: (event) => set((s) => {
        const next = [event, ...s.events].slice(0, MAX_SYSTEM_EVENTS);
        return { events: next, unreadCount: s.unreadCount + 1 };
      }),
      markAllRead: () => set((s) => ({
        events: s.events.map((e) => ({ ...e, read: true })),
        unreadCount: 0
      })),
      clearAll: () => set({ events: [], unreadCount: 0 })
    }));
    useReminderAlertsStore = create((set) => ({
      alerts: [],
      pushAlert: (alert) => set((state) => {
        const deduped = state.alerts.filter(
          (item) => item.agentId !== alert.agentId || item.sessionId !== alert.sessionId || item.content !== alert.content
        );
        return { alerts: [alert, ...deduped].slice(0, 5) };
      }),
      dismissAlert: (id) => set((state) => ({ alerts: state.alerts.filter((item) => item.id !== id) })),
      clearAlerts: () => set({ alerts: [] })
    }));
    useConnectionStore = create((set) => ({
      connected: false,
      reason: "none",
      reconnectAttempt: 0,
      nextRetryMs: 1e3,
      update: (state) => set({
        connected: state.connected,
        reason: state.reason,
        reconnectAttempt: state.reconnectAttempt,
        nextRetryMs: state.nextRetryMs
      })
    }));
    _initialTheme = resolveInitialTheme();
    applyThemeClass(_initialTheme);
    useThemeStore = create((set) => ({
      theme: _initialTheme,
      setTheme: (theme) => {
        set({ theme });
        localStorage.setItem("blockcell_theme", theme);
        applyThemeClass(theme);
      }
    }));
    useAgentStore = create((set) => ({
      selectedAgentId: resolveInitialAgentId(),
      agents: [{ id: "default", name: "default" }],
      setSelectedAgent: (id) => {
        localStorage.setItem("blockcell_selected_agent", id);
        set({ selectedAgentId: id });
      },
      setAgents: (agents) => set({ agents })
    }));
    useSidebarStore = create((set) => ({
      isOpen: true,
      activePage: resolveInitialActivePage(),
      toggle: () => set((s) => ({ isOpen: !s.isOpen })),
      setOpen: (v) => set({ isOpen: v }),
      setActivePage: (page) => {
        set({ activePage: page });
        localStorage.setItem("blockcell_active_page", page);
        setHashFromPage(page);
      }
    }));
    if (typeof window !== "undefined") {
      const w = window;
      if (!w.__blockcell_hash_listener_installed) {
        w.__blockcell_hash_listener_installed = true;
        const initial = getPageFromHash();
        if (!initial) {
          setHashFromPage(resolveInitialActivePage());
        }
        window.addEventListener("hashchange", () => {
          const page = getPageFromHash();
          if (!page) return;
          const state = useSidebarStore.getState();
          if (state.activePage !== page) {
            useSidebarStore.setState({ activePage: page });
            localStorage.setItem("blockcell_active_page", page);
          }
        });
      }
    }
  }
});

// src/lib/auth.ts
function browserSessionStorage() {
  return typeof window === "undefined" ? void 0 : window.sessionStorage;
}
function browserLocalStorage() {
  return typeof window === "undefined" ? void 0 : window.localStorage;
}
function getAuthToken(session = browserSessionStorage(), local = browserLocalStorage()) {
  const current = session?.getItem(TOKEN_KEY) ?? null;
  if (current) return current;
  const legacy = local?.getItem(TOKEN_KEY) ?? null;
  if (legacy && session) session.setItem(TOKEN_KEY, legacy);
  if (legacy) local?.removeItem(TOKEN_KEY);
  return legacy;
}
function clearAuthToken(session = browserSessionStorage(), local = browserLocalStorage()) {
  session?.removeItem(TOKEN_KEY);
  local?.removeItem(TOKEN_KEY);
}
function authProtocol(token) {
  const encoded = [...new TextEncoder().encode(token)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  return `blockcell-auth.${encoded}`;
}
var TOKEN_KEY;
var init_auth = __esm({
  "src/lib/auth.ts"() {
    TOKEN_KEY = "blockcell_token";
  }
});

// src/lib/ws-connection.ts
function forCurrentSocket(current, socket, callback) {
  return (...args) => {
    if (current() === socket) callback(...args);
  };
}
function sendJson(socket, data, openState = 1) {
  if (!socket || socket.readyState !== openState) return false;
  socket.send(JSON.stringify(data));
  return true;
}
var init_ws_connection = __esm({
  "src/lib/ws-connection.ts"() {
  }
});

// src/lib/ws.ts
var ws_exports = {};
__export(ws_exports, {
  wsManager: () => wsManager
});
function resolveWsUrl() {
  if (typeof window !== "undefined" && window.BLOCKCELL_WS_URL) return window.BLOCKCELL_WS_URL;
  const runtimeBase = typeof window !== "undefined" && window.BLOCKCELL_API_BASE;
  if (!runtimeBase && import.meta.env.VITE_WS_URL) return import.meta.env.VITE_WS_URL;
  const base = runtimeBase || import.meta.env.VITE_API_BASE || "http://localhost:18790";
  return `${base.replace(/^http/, "ws").replace(/\/+$/, "")}/v1/ws`;
}
var WebSocketManager, wsManager;
var init_ws = __esm({
  "src/lib/ws.ts"() {
    init_auth();
    init_ws_connection();
    WebSocketManager = class {
      ws = null;
      listeners = /* @__PURE__ */ new Map();
      connectionListeners = /* @__PURE__ */ new Set();
      reconnectTimer = null;
      reconnectDelay = 1e3;
      maxReconnectDelay = 3e4;
      maxReconnectAttempts = 20;
      url;
      shouldReconnect = true;
      _reconnectAttempt = 0;
      _reason = "none";
      _wasConnected = false;
      _emitTimer = null;
      _emitScheduled = false;
      constructor() {
        this.url = resolveWsUrl();
      }
      connect() {
        if (this.ws?.readyState === WebSocket.OPEN || this.ws?.readyState === WebSocket.CONNECTING) return;
        if (this._reason === "reconnect_exhausted") return;
        this.shouldReconnect = true;
        this._reason = "connecting";
        this.emitConnectionState();
        try {
          const token = getAuthToken();
          const socket = token ? new WebSocket(this.url, [authProtocol(token)]) : new WebSocket(this.url);
          this.ws = socket;
          socket.onopen = forCurrentSocket(() => this.ws, socket, () => {
            this.reconnectDelay = 1e3;
            this._reconnectAttempt = 0;
            this._reason = "none";
            this._wasConnected = true;
            this.emitInternal("_connected");
            this.emitConnectionState();
          });
          socket.onmessage = forCurrentSocket(() => this.ws, socket, (event) => {
            try {
              const data = JSON.parse(event.data);
              this.emit(data.type, data);
              this.emit("*", data);
            } catch {
            }
          });
          socket.onclose = forCurrentSocket(() => this.ws, socket, (event) => {
            if (event.code === 4401) {
              this._reason = "auth_failed";
              this.shouldReconnect = false;
              if (this.reconnectTimer) {
                clearTimeout(this.reconnectTimer);
                this.reconnectTimer = null;
              }
            } else {
              this._reason = this._wasConnected ? "network_error" : "server_down";
            }
            this._wasConnected = false;
            this.emitInternal("_disconnected");
            this.emitConnectionState();
            if (this.shouldReconnect && this._reason !== "auth_failed") {
              this.scheduleReconnect();
            }
          });
          socket.onerror = forCurrentSocket(() => this.ws, socket, () => {
            if (socket.readyState === WebSocket.OPEN || socket.readyState === WebSocket.CONNECTING) {
              socket.close();
            }
          });
        } catch {
          this._reason = "network_error";
          this.emitConnectionState();
          this.scheduleReconnect();
        }
      }
      disconnect() {
        this.shouldReconnect = false;
        if (this.reconnectTimer) {
          clearTimeout(this.reconnectTimer);
          this.reconnectTimer = null;
        }
        this.ws?.close();
        this.ws = null;
        this._reason = "none";
        this._reconnectAttempt = 0;
        this.emitConnectionState();
      }
      /** Force reconnect — used by the overlay's "Retry" button */
      forceReconnect() {
        if (this.reconnectTimer) {
          clearTimeout(this.reconnectTimer);
          this.reconnectTimer = null;
        }
        this.shouldReconnect = true;
        this.ws?.close();
        this.ws = null;
        this.reconnectDelay = 1e3;
        this._reconnectAttempt = 0;
        this._reason = "connecting";
        this._wasConnected = false;
        this.emitConnectionState();
        this.connect();
      }
      /** Re-login: clear token and signal auth_failed so App shows login */
      relogin() {
        this.disconnect();
        clearAuthToken();
        window.location.reload();
      }
      scheduleReconnect() {
        if (this.reconnectTimer) return;
        if (this._reconnectAttempt >= this.maxReconnectAttempts) {
          this.shouldReconnect = false;
          this._reason = "reconnect_exhausted";
          this.emitConnectionState();
          return;
        }
        this._reconnectAttempt++;
        const delay = this.reconnectDelay;
        this.emitConnectionState();
        this.reconnectTimer = setTimeout(() => {
          this.reconnectTimer = null;
          this.reconnectDelay = Math.min(this.reconnectDelay * 2, this.maxReconnectDelay);
          this.connect();
        }, delay);
      }
      send(data) {
        return sendJson(this.ws, data, WebSocket.OPEN);
      }
      sendChat(content, chatId, media = [], agentId) {
        return this.send({ type: "chat", content, chat_id: chatId, media, agent_id: agentId });
      }
      sendCancel(chatId = "default", agentId) {
        return this.send({ type: "cancel", chat_id: chatId, agent_id: agentId });
      }
      sendConfirmResponse(requestId, approved) {
        return this.send({ type: "confirm_response", request_id: requestId, approved });
      }
      on(event, listener) {
        if (!this.listeners.has(event)) {
          this.listeners.set(event, /* @__PURE__ */ new Set());
        }
        this.listeners.get(event).add(listener);
        return () => this.off(event, listener);
      }
      off(event, listener) {
        this.listeners.get(event)?.delete(listener);
      }
      onConnectionChange(listener) {
        this.connectionListeners.add(listener);
        return () => this.connectionListeners.delete(listener);
      }
      emit(event, data) {
        this.listeners.get(event)?.forEach((fn) => fn(data));
      }
      /** Emit internal events (like _connected/_disconnected) without triggering '*' wildcard */
      emitInternal(event) {
        this.listeners.get(event)?.forEach((fn) => fn({ type: "token" }));
      }
      emitConnectionState() {
        if (this._emitScheduled) return;
        this._emitScheduled = true;
        if (this._emitTimer) clearTimeout(this._emitTimer);
        this._emitTimer = setTimeout(() => {
          this._emitTimer = null;
          this._emitScheduled = false;
          const state = this.connectionState;
          this.connectionListeners.forEach((fn) => fn(state));
        }, 100);
      }
      get connected() {
        return this.ws?.readyState === WebSocket.OPEN;
      }
      get connectionState() {
        return {
          connected: this.ws?.readyState === WebSocket.OPEN,
          reason: this._reason,
          reconnectAttempt: this._reconnectAttempt,
          nextRetryMs: this.reconnectDelay
        };
      }
    };
    wsManager = new WebSocketManager();
  }
});

// src/lib/store.test.ts
import test from "node:test";
import assert from "node:assert/strict";
function createLocalStorage(storage2) {
  return {
    getItem(key) {
      return storage2.has(key) ? storage2.get(key) : null;
    },
    setItem(key, value) {
      storage2.set(key, String(value));
    },
    removeItem(key) {
      storage2.delete(key);
    },
    clear() {
      storage2.clear();
    }
  };
}
var storage = /* @__PURE__ */ new Map();
var localStorageMock = createLocalStorage(storage);
var NotificationMock = class {
  static permission = "denied";
  static async requestPermission() {
    return "denied";
  }
  onclick = null;
  constructor(_title, _options) {
  }
  close() {
  }
};
Object.assign(globalThis, {
  localStorage: localStorageMock,
  Notification: NotificationMock,
  document: {
    hasFocus: () => true,
    documentElement: {
      classList: {
        toggle() {
        }
      }
    }
  }
});
Object.assign(globalThis, {
  window: {
    BLOCKCELL_API_BASE: "http://localhost:18790",
    BLOCKCELL_WS_URL: "ws://localhost:18790/v1/ws",
    localStorage: localStorageMock,
    location: { reload() {
    }, hash: "" },
    focus() {
    },
    matchMedia() {
      return { matches: false, addEventListener() {
      }, removeEventListener() {
      } };
    },
    addEventListener() {
    },
    Notification: NotificationMock
  }
});
var { useChatStore: useChatStore2 } = await Promise.resolve().then(() => (init_store(), store_exports));
function resetStore(currentSessionId = "chat-1") {
  storage.clear();
  localStorageMock.setItem("blockcell_selected_agent", "default");
  useChatStore2.setState({
    sessions: [],
    currentSessionId,
    currentSessionScope: void 0,
    messages: [],
    isConnected: false,
    isLoading: false,
    pendingFocusSessionId: void 0,
    pendingFocusText: void 0
  });
}
test("message_done does not duplicate a completed streaming assistant reply", () => {
  resetStore();
  const store = useChatStore2.getState();
  const content = "\u2705 \u5DF2\u8BBE\u7F6E30\u79D2\u540E\u7684\u7761\u89C9\u63D0\u9192\uFF01";
  store.handleWsEvent({ type: "token", chat_id: "chat-1", delta: content });
  store.handleWsEvent({ type: "message_done", chat_id: "chat-1" });
  store.handleWsEvent({ type: "message_done", chat_id: "chat-1", content });
  const { messages } = useChatStore2.getState();
  assert.equal(messages.length, 1);
  assert.equal(messages[0].content, content);
  assert.equal(messages[0].streaming, false);
});
test("stream_reset drops the current streaming assistant message", () => {
  resetStore();
  const store = useChatStore2.getState();
  store.handleWsEvent({ type: "token", chat_id: "chat-1", delta: "partial reply" });
  store.handleWsEvent({ type: "stream_reset", chat_id: "chat-1" });
  const { messages } = useChatStore2.getState();
  assert.equal(messages.length, 0);
});
test("literal underscores do not receive colon session tokens", () => {
  resetStore("a_b");
  useChatStore2.getState().handleWsEvent({ type: "token", agent_id: "default", chat_id: "a:b", delta: "foreign" });
  assert.equal(useChatStore2.getState().messages.length, 0);
});
test("old subscriptions cannot reset or error the current session", () => {
  resetStore("chat-B");
  const store = useChatStore2.getState();
  store.handleWsEvent({ type: "token", agent_id: "default", chat_id: "chat-B", delta: "keep" });
  store.setLoading(true);
  for (const agent_id of ["default", "ops"]) {
    store.handleWsEvent({ type: "stream_reset", agent_id, chat_id: "chat-A" });
    store.handleWsEvent({ type: "error", agent_id, chat_id: "chat-A", message: "foreign error" });
  }
  assert.equal(useChatStore2.getState().messages.length, 1);
  assert.equal(useChatStore2.getState().messages[0].content, "keep");
  assert.equal(useChatStore2.getState().isLoading, true);
});
test("unscoped connection errors do not change a chat", () => {
  resetStore("chat-B");
  useChatStore2.getState().setLoading(true);
  useChatStore2.getState().handleWsEvent({ type: "error", message: "connection failure" });
  assert.equal(useChatStore2.getState().messages.length, 0);
  assert.equal(useChatStore2.getState().isLoading, true);
});
test("message_done still appends a new assistant reply when content changes", () => {
  resetStore();
  const store = useChatStore2.getState();
  const preamble = "\u6211\u6765\u4E3A\u60A8\u8BBE\u7F6E\u4E00\u4E2A30\u79D2\u540E\u7684\u7761\u89C9\u63D0\u9192\u3002";
  const finalReply = "\u2705 \u5DF2\u8BBE\u7F6E30\u79D2\u540E\u7684\u7761\u89C9\u63D0\u9192\uFF01";
  store.handleWsEvent({ type: "token", chat_id: "chat-1", delta: preamble });
  store.handleWsEvent({ type: "message_done", chat_id: "chat-1" });
  store.handleWsEvent({ type: "message_done", chat_id: "chat-1", content: finalReply });
  const { messages } = useChatStore2.getState();
  assert.equal(messages.length, 2);
  assert.equal(messages[0].content, preamble);
  assert.equal(messages[1].content, finalReply);
});
test("message_done does not keep pseudo tool-call text as a visible assistant message", () => {
  resetStore();
  const store = useChatStore2.getState();
  const toolTrace = "\u6211\u6765\u5E2E\u60A8\u67E5\u770B\u4E0A\u4E00\u7EA7\u76EE\u5F55\u7684\u5185\u5BB9\u3002<tool_call><function=list_dir><parameter=path>/Users/apple/.blockcell</parameter></function></tool_call>";
  const finalReply = "\u4E0A\u4E00\u7EA7\u76EE\u5F55\u5305\u542B 3 \u4E2A\u6587\u4EF6\u5939\u548C 2 \u4E2A\u6587\u4EF6\u3002";
  store.handleWsEvent({ type: "token", chat_id: "chat-1", delta: toolTrace });
  store.handleWsEvent({ type: "message_done", chat_id: "chat-1" });
  store.handleWsEvent({ type: "message_done", chat_id: "chat-1", content: finalReply });
  const { messages } = useChatStore2.getState();
  assert.equal(messages.length, 1);
  assert.equal(messages[0].content, finalReply);
  assert.equal(messages[0].streaming, false);
});
test("tool_call_start with the same call_id does not create duplicate tool cards", () => {
  resetStore();
  const store = useChatStore2.getState();
  store.handleWsEvent({
    type: "tool_call_start",
    chat_id: "chat-1",
    call_id: "call_1",
    tool: "list_dir",
    params: {}
  });
  store.handleWsEvent({
    type: "tool_call_start",
    chat_id: "chat-1",
    call_id: "call_1",
    tool: "list_dir",
    params: { path: "/Users/apple/.blockcell/workspace" }
  });
  const { messages } = useChatStore2.getState();
  assert.equal(messages.length, 1);
  assert.equal(messages[0].toolCalls?.length, 1);
  assert.deepEqual(messages[0].toolCalls?.[0].params, {
    path: "/Users/apple/.blockcell/workspace"
  });
});
test("session_bound names a new session from the first user message before refresh", () => {
  resetStore("");
  useChatStore2.setState({
    messages: [
      {
        id: "user_1",
        role: "user",
        content: "\u67E5\u770B\u6DF1\u5733\u660E\u5929\u5929\u6C14",
        timestamp: Date.now()
      }
    ]
  });
  useChatStore2.getState().handleWsEvent({
    type: "session_bound",
    session_id: "sid~ws_default_1777350000000",
    chat_id: "default:1777350000000",
    client_chat_id: "",
    agent_id: "default"
  });
  const { sessions, currentSessionId } = useChatStore2.getState();
  assert.equal(currentSessionId, "sid~ws_default_1777350000000");
  assert.equal(sessions.length, 1);
  assert.equal(sessions[0].id, "sid~ws_default_1777350000000");
  assert.equal(sessions[0].name, "\u67E5\u770B\u6DF1\u5733\u660E\u5929\u5929\u6C14");
  assert.equal(useChatStore2.getState().getCurrentChatId(), "default:1777350000000");
});
test("session handles send and cancel using the original chat ID without conversion", async () => {
  const { wsManager: wsManager2 } = await Promise.resolve().then(() => (init_ws(), ws_exports));
  const transport = wsManager2;
  const previousSocket = transport.ws;
  const previousWebSocket = globalThis.WebSocket;
  Object.assign(globalThis, { WebSocket: { OPEN: 1 } });
  const sent = [];
  transport.ws = { readyState: 1, send: (value) => sent.push(JSON.parse(value)) };
  try {
    for (const [id, chat_id] of [["sid~ws_a_b", "a:b"], ["sid~s~ws~3Aa_b", "a_b"], ["sid~ws_default_123", "default:123"]]) {
      resetStore(id);
      useChatStore2.getState().setSessions([{ id, chat_id, channel: "ws", agent_id: "default", name: chat_id, message_count: 0, updated_at: "" }]);
      const originalChatId = useChatStore2.getState().getCurrentChatId();
      assert.equal(originalChatId, chat_id);
      assert.equal(wsManager2.sendChat("hello", originalChatId, [], "default"), true);
      assert.equal(wsManager2.sendCancel(originalChatId, "default"), true);
      assert.deepEqual(sent.splice(0).map((message) => message.chat_id), [chat_id, chat_id]);
      useChatStore2.getState().handleWsEvent({ type: "token", agent_id: "default", chat_id, delta: "own" });
      assert.equal(useChatStore2.getState().messages[0].content, "own");
    }
  } finally {
    transport.ws = previousSocket;
    Object.assign(globalThis, { WebSocket: previousWebSocket });
  }
});
test("a delayed binding cannot switch an unrelated active session", () => {
  resetStore("a_b");
  useChatStore2.getState().addMessage({ id: "user_other", role: "user", content: "unrelated title", timestamp: 1 });
  useChatStore2.getState().handleWsEvent({ type: "session_bound", session_id: "sid~ws_a_b", agent_id: "default", chat_id: "a:b", client_chat_id: "" });
  const state = useChatStore2.getState();
  assert.equal(state.currentSessionId, "a_b");
  assert.equal(state.messages[0].content, "unrelated title");
  assert.notEqual(state.sessions[0].name, "unrelated title");
});
test("a list refresh before first persistence preserves the bound conversation scope", () => {
  resetStore("");
  const store = useChatStore2.getState();
  store.handleWsEvent({ type: "session_bound", session_id: "sid~s~ws~3Aa_b", channel: "ws", agent_id: "default", chat_id: "a_b", client_chat_id: "" });
  useChatStore2.getState().setSessions([]);
  assert.equal(useChatStore2.getState().getCurrentChatId(), "a_b");
  useChatStore2.getState().handleWsEvent({ type: "token", channel: "ws", agent_id: "default", chat_id: "a_b", delta: "first reply" });
  assert.equal(useChatStore2.getState().messages[0]?.content, "first reply");
});
test("a delayed WebSocket binding cannot switch the same chat ID in another channel or account", () => {
  for (const scope of [{ id: "sid~s~telegram~3Aa_b", channel: "telegram", account_id: void 0 }, { id: "sid~s~ws~3Aaccount~3A4~3Aworka_b", channel: "ws", account_id: "work" }]) {
    resetStore(scope.id);
    useChatStore2.getState().setSessions([{ ...scope, chat_id: "a_b", agent_id: "default", name: "other scope", message_count: 0, updated_at: "" }]);
    useChatStore2.getState().handleWsEvent({ type: "session_bound", session_id: "sid~s~ws~3Aa_b", channel: "ws", agent_id: "default", chat_id: "a_b", client_chat_id: "a_b" });
    assert.equal(useChatStore2.getState().currentSessionId, scope.id);
  }
});
test("background reminders keep server-provided scope for later sending", () => {
  resetStore("sid~ws_other");
  useChatStore2.getState().handleWsEvent({ type: "message_done", channel: "ws", agent_id: "default", session_id: "sid~s~ws~3Aremind_123", chat_id: "remind_123", content: "\u23F0 reminder", background_delivery: true, delivery_kind: "cron" });
  useChatStore2.getState().setCurrentSession("sid~s~ws~3Aremind_123");
  assert.equal(useChatStore2.getState().getCurrentChatId(), "remind_123");
});
test("only server-provided unique legacy aliases migrate cached session IDs", () => {
  resetStore("default_123");
  const session = { id: "sid~ws_default_123", chat_id: "default:123", legacy_id: "default_123", channel: "ws", agent_id: "default", name: "default", message_count: 0, updated_at: "" };
  useChatStore2.getState().setSessions([session]);
  assert.equal(useChatStore2.getState().currentSessionId, session.id);
  assert.equal(useChatStore2.getState().getCurrentChatId(), "default:123");
  resetStore("a_b");
  useChatStore2.getState().setSessions([{ ...session, id: "sid~ws_a_b", legacy_id: "a_b" }, { ...session, id: "sid~s~ws~3Aa_b", legacy_id: "a_b" }]);
  assert.equal(useChatStore2.getState().currentSessionId, "a_b");
  assert.equal(useChatStore2.getState().getCurrentChatId(), void 0);
});
test("reset and error require the current channel and Agent, and own errors stop loading", () => {
  resetStore("sid~s~ws~3Aa_b");
  useChatStore2.getState().setSessions([{ id: "sid~s~ws~3Aa_b", chat_id: "a_b", channel: "ws", agent_id: "default", name: "B", message_count: 0, updated_at: "" }]);
  const store = useChatStore2.getState();
  store.handleWsEvent({ type: "token", channel: "ws", agent_id: "default", chat_id: "a_b", delta: "keep" });
  store.setLoading(true);
  for (const scope of [{ channel: "telegram", agent_id: "default" }, { channel: "ws", agent_id: "ops" }]) {
    store.handleWsEvent({ type: "stream_reset", chat_id: "a_b", ...scope });
    store.handleWsEvent({ type: "error", chat_id: "a_b", message: "foreign", ...scope });
  }
  assert.equal(useChatStore2.getState().messages.length, 1);
  assert.equal(useChatStore2.getState().isLoading, true);
  store.handleWsEvent({ type: "error", channel: "ws", agent_id: "default", chat_id: "a_b", message: "own failure" });
  assert.equal(useChatStore2.getState().messages[1].content, "\u274C Error: own failure");
  assert.equal(useChatStore2.getState().isLoading, false);
});
test("thinking event creates streaming assistant message when no assistant exists", () => {
  resetStore();
  const store = useChatStore2.getState();
  store.handleWsEvent({ type: "thinking", chat_id: "chat-1", content: "\u6211\u5728\u601D\u8003" });
  const { messages } = useChatStore2.getState();
  assert.equal(messages.length, 1);
  assert.equal(messages[0].role, "assistant");
  assert.equal(messages[0].streaming, true);
  assert.equal(messages[0].reasoning, "\u6211\u5728\u601D\u8003");
  assert.equal(messages[0].content, "");
});
test("token after thinking appends to the same assistant message", () => {
  resetStore();
  const store = useChatStore2.getState();
  store.handleWsEvent({ type: "thinking", chat_id: "chat-1", content: "\u6211\u5728\u601D\u8003" });
  store.handleWsEvent({ type: "token", chat_id: "chat-1", delta: "\u4F60\u597D\uFF01" });
  const { messages } = useChatStore2.getState();
  assert.equal(messages.length, 1);
  assert.equal(messages[0].role, "assistant");
  assert.equal(messages[0].reasoning, "\u6211\u5728\u601D\u8003");
  assert.equal(messages[0].content, "\u4F60\u597D\uFF01");
  assert.equal(messages[0].streaming, true);
});
test("message_done preserves reasoning and ends streaming after thinking-first flow", () => {
  resetStore();
  const store = useChatStore2.getState();
  store.handleWsEvent({ type: "thinking", chat_id: "chat-1", content: "\u6211\u5728\u601D\u8003" });
  store.handleWsEvent({ type: "token", chat_id: "chat-1", delta: "\u4F60\u597D\uFF01" });
  store.handleWsEvent({ type: "message_done", chat_id: "chat-1", content: "\u4F60\u597D\uFF01" });
  const { messages } = useChatStore2.getState();
  assert.equal(messages.length, 1);
  assert.equal(messages[0].streaming, false);
  assert.equal(messages[0].reasoning, "\u6211\u5728\u601D\u8003");
  assert.equal(messages[0].content, "\u4F60\u597D\uFF01");
});
test("tool_call_result marks tool card as error when is_error is true and done otherwise", () => {
  resetStore();
  const store = useChatStore2.getState();
  store.handleWsEvent({
    type: "tool_call_start",
    chat_id: "chat-1",
    call_id: "call_ok",
    tool: "read_file",
    params: { path: "README.md" }
  });
  store.handleWsEvent({
    type: "tool_call_start",
    chat_id: "chat-1",
    call_id: "call_err",
    tool: "exec",
    params: { command: "rm -rf /" }
  });
  store.handleWsEvent({
    type: "tool_call_result",
    chat_id: "chat-1",
    call_id: "call_ok",
    tool: "read_file",
    result: "ok content",
    is_error: false,
    outcome: "succeeded",
    duration_ms: 12
  });
  store.handleWsEvent({
    type: "tool_call_result",
    chat_id: "chat-1",
    call_id: "call_err",
    tool: "exec",
    result: { error: "Policy denied", policy: "tool_policy" },
    is_error: true,
    outcome: "rejected",
    duration_ms: 1
  });
  const { messages } = useChatStore2.getState();
  assert.equal(messages.length, 1);
  assert.equal(messages[0].toolCalls?.length, 2);
  assert.equal(messages[0].toolCalls?.[0].status, "done");
  assert.equal(messages[0].toolCalls?.[1].status, "error");
});
/*! Bundled license information:

react/cjs/react.production.min.js:
  (**
   * @license React
   * react.production.min.js
   *
   * Copyright (c) Facebook, Inc. and its affiliates.
   *
   * This source code is licensed under the MIT license found in the
   * LICENSE file in the root directory of this source tree.
   *)

react/cjs/react.development.js:
  (**
   * @license React
   * react.development.js
   *
   * Copyright (c) Facebook, Inc. and its affiliates.
   *
   * This source code is licensed under the MIT license found in the
   * LICENSE file in the root directory of this source tree.
   *)

use-sync-external-store/cjs/use-sync-external-store-shim.production.js:
  (**
   * @license React
   * use-sync-external-store-shim.production.js
   *
   * Copyright (c) Meta Platforms, Inc. and affiliates.
   *
   * This source code is licensed under the MIT license found in the
   * LICENSE file in the root directory of this source tree.
   *)

use-sync-external-store/cjs/use-sync-external-store-shim.development.js:
  (**
   * @license React
   * use-sync-external-store-shim.development.js
   *
   * Copyright (c) Meta Platforms, Inc. and affiliates.
   *
   * This source code is licensed under the MIT license found in the
   * LICENSE file in the root directory of this source tree.
   *)

use-sync-external-store/cjs/use-sync-external-store-shim/with-selector.production.js:
  (**
   * @license React
   * use-sync-external-store-shim/with-selector.production.js
   *
   * Copyright (c) Meta Platforms, Inc. and affiliates.
   *
   * This source code is licensed under the MIT license found in the
   * LICENSE file in the root directory of this source tree.
   *)

use-sync-external-store/cjs/use-sync-external-store-shim/with-selector.development.js:
  (**
   * @license React
   * use-sync-external-store-shim/with-selector.development.js
   *
   * Copyright (c) Meta Platforms, Inc. and affiliates.
   *
   * This source code is licensed under the MIT license found in the
   * LICENSE file in the root directory of this source tree.
   *)
*/
