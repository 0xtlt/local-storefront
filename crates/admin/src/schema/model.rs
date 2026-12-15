//! Data model of a parsed GraphQL schema.
//!
//! Shared between the runtime `schema` module and `build.rs` so the pre-parsed binary
//! representation encodes and decodes the exact same types without duplication.

use std::collections::HashMap;
use std::fmt;

use indexmap::IndexMap;
use serde_json::Value;

/// A GraphQL schema.
#[derive(Debug, PartialEq)]
pub struct Schema {
    pub(super) description: Option<String>,
    pub(super) query_type: String,
    pub(super) mutation_type: Option<String>,
    pub(super) subscription_type: Option<String>,
    /// Every type, in the order of the SDL (the order Shopify's introspection lists them in), the
    /// introspection types last.
    pub(super) types: IndexMap<String, TypeDef>,
    pub(super) directives: IndexMap<String, DirectiveDef>,
    /// For each connection type, the type of its nodes.
    pub(super) connections: HashMap<String, String>,
    /// The fields every query may select without the schema declaring them: `__typename` on
    /// every object, interface and union, `__schema` and `__type(name:)` on the query root.
    pub(super) meta: [Field; 3],
}

/// What kind of type a type is, as introspection names it (`__TypeKind`, without the
/// wrapping kinds).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Scalar,
    Object,
    Interface,
    Union,
    Enum,
    InputObject,
}

impl Kind {
    /// The name of the kind in `__TypeKind`: `OBJECT`.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Scalar => "SCALAR",
            Kind::Object => "OBJECT",
            Kind::Interface => "INTERFACE",
            Kind::Union => "UNION",
            Kind::Enum => "ENUM",
            Kind::InputObject => "INPUT_OBJECT",
        }
    }
}

/// A named type. Which of its parts are filled depends on its kind: `fields` and `interfaces`
/// for objects and interfaces, `possible_types` for interfaces and unions, `enum_values` for
/// enums, `input_fields` for input objects.
#[derive(Debug, PartialEq)]
pub struct TypeDef {
    pub name: String,
    pub kind: Kind,
    pub description: Option<String>,
    pub fields: IndexMap<String, Field>,
    pub interfaces: Vec<String>,
    /// The object types a value of an interface or a union can be, by name. For an interface,
    /// the object types that declare it.
    pub possible_types: Vec<String>,
    pub enum_values: IndexMap<String, EnumValue>,
    pub input_fields: IndexMap<String, InputValue>,
    /// An input object marked `@oneOf`: exactly one of its fields is given, and not `null`.
    pub one_of: bool,
    /// `@specifiedBy(url:)` of a scalar.
    pub specified_by_url: Option<String>,
}

impl TypeDef {
    /// A field of an object or an interface.
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.get(name)
    }

    /// A field of an input object.
    pub fn input_field(&self, name: &str) -> Option<&InputValue> {
        self.input_fields.get(name)
    }

    /// A scalar or an enum: a field of this type has no selection.
    pub fn is_leaf(&self) -> bool {
        matches!(self.kind, Kind::Scalar | Kind::Enum)
    }

    /// An object, an interface or a union: a field of this type has a selection.
    pub fn is_composite(&self) -> bool {
        matches!(self.kind, Kind::Object | Kind::Interface | Kind::Union)
    }

    /// An interface or a union: the object type of a value is only known when it is resolved.
    pub fn is_abstract(&self) -> bool {
        matches!(self.kind, Kind::Interface | Kind::Union)
    }

    /// A scalar, an enum or an input object: a type a variable or an argument can have.
    pub fn is_input(&self) -> bool {
        matches!(self.kind, Kind::Scalar | Kind::Enum | Kind::InputObject)
    }
}

/// A field of an object or an interface.
#[derive(Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub description: Option<String>,
    pub args: IndexMap<String, InputValue>,
    pub ty: TypeRef,
    /// The reason of `@deprecated`, when the field is deprecated.
    pub deprecation: Option<String>,
}

impl Field {
    pub fn arg(&self, name: &str) -> Option<&InputValue> {
        self.args.get(name)
    }
}

/// An argument of a field or a directive, or a field of an input object.
#[derive(Debug, PartialEq)]
pub struct InputValue {
    pub name: String,
    pub description: Option<String>,
    pub ty: TypeRef,
    /// The default value, as JSON (an enum value is its name).
    pub default_value: Option<Value>,
    /// The default value as a GraphQL literal, as introspection writes it (`defaultValue`).
    pub default_literal: Option<String>,
    pub deprecation: Option<String>,
}

impl InputValue {
    /// Whether the value must be given: a non-null type without a default.
    pub fn is_required(&self) -> bool {
        self.ty.is_non_null() && self.default_value.is_none()
    }
}

/// A value of an enum.
#[derive(Debug, PartialEq)]
pub struct EnumValue {
    pub name: String,
    pub description: Option<String>,
    pub deprecation: Option<String>,
}

/// A directive the schema declares.
#[derive(Debug, PartialEq)]
pub struct DirectiveDef {
    pub name: String,
    pub description: Option<String>,
    pub locations: Vec<DirectiveLocation>,
    pub args: IndexMap<String, InputValue>,
    pub repeatable: bool,
}

/// Where a directive can be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectiveLocation {
    Query,
    Mutation,
    Subscription,
    Field,
    FragmentDefinition,
    FragmentSpread,
    InlineFragment,
    VariableDefinition,
    Schema,
    Scalar,
    Object,
    FieldDefinition,
    ArgumentDefinition,
    Interface,
    Union,
    Enum,
    EnumValue,
    InputObject,
    InputFieldDefinition,
}

impl DirectiveLocation {
    /// The name of the location in `__DirectiveLocation`: `FIELD`.
    pub fn as_str(self) -> &'static str {
        match self {
            DirectiveLocation::Query => "QUERY",
            DirectiveLocation::Mutation => "MUTATION",
            DirectiveLocation::Subscription => "SUBSCRIPTION",
            DirectiveLocation::Field => "FIELD",
            DirectiveLocation::FragmentDefinition => "FRAGMENT_DEFINITION",
            DirectiveLocation::FragmentSpread => "FRAGMENT_SPREAD",
            DirectiveLocation::InlineFragment => "INLINE_FRAGMENT",
            DirectiveLocation::VariableDefinition => "VARIABLE_DEFINITION",
            DirectiveLocation::Schema => "SCHEMA",
            DirectiveLocation::Scalar => "SCALAR",
            DirectiveLocation::Object => "OBJECT",
            DirectiveLocation::FieldDefinition => "FIELD_DEFINITION",
            DirectiveLocation::ArgumentDefinition => "ARGUMENT_DEFINITION",
            DirectiveLocation::Interface => "INTERFACE",
            DirectiveLocation::Union => "UNION",
            DirectiveLocation::Enum => "ENUM",
            DirectiveLocation::EnumValue => "ENUM_VALUE",
            DirectiveLocation::InputObject => "INPUT_OBJECT",
            DirectiveLocation::InputFieldDefinition => "INPUT_FIELD_DEFINITION",
        }
    }
}

/// The type of a field, an argument or a variable: a named type, or a list or non-null
/// wrapping of one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TypeRef {
    Named(String),
    List(Box<TypeRef>),
    NonNull(Box<TypeRef>),
}

impl TypeRef {
    /// The named type inside the wrappings: `Product` for `[Product!]!`.
    pub fn named(&self) -> &str {
        match self {
            TypeRef::Named(name) => name,
            TypeRef::List(inner) | TypeRef::NonNull(inner) => inner.named(),
        }
    }

    pub fn is_non_null(&self) -> bool {
        matches!(self, TypeRef::NonNull(_))
    }

    /// Whether the type is a list, non-null or not.
    pub fn is_list(&self) -> bool {
        matches!(self.nullable(), TypeRef::List(_))
    }

    /// The type without its outer non-null: `[Product!]` for `[Product!]!`.
    pub fn nullable(&self) -> &TypeRef {
        match self {
            TypeRef::NonNull(inner) => inner,
            other => other,
        }
    }

    /// The type of the items of a list type (`Product!` for `[Product!]!`), `None` when the type
    /// is not a list.
    pub fn item(&self) -> Option<&TypeRef> {
        match self.nullable() {
            TypeRef::List(inner) => Some(inner),
            _ => None,
        }
    }

    /// How deeply lists nest: 0 for `Product!`, 1 for `[Product!]!`.
    pub fn list_depth(&self) -> usize {
        match self {
            TypeRef::Named(_) => 0,
            TypeRef::NonNull(inner) => inner.list_depth(),
            TypeRef::List(inner) => 1 + inner.list_depth(),
        }
    }
}

impl fmt::Display for TypeRef {
    /// The type as GraphQL writes it: `[Product!]!`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TypeRef::Named(name) => f.write_str(name),
            TypeRef::List(inner) => write!(f, "[{inner}]"),
            TypeRef::NonNull(inner) => write!(f, "{inner}!"),
        }
    }
}

/// `__typename`, `__schema` and `__type`, as graphql-ruby declares them.
pub(super) fn meta_fields() -> [Field; 3] {
    let non_null = |name: &str| TypeRef::NonNull(Box::new(TypeRef::Named(name.to_string())));
    let field = |name: &str, description: &str, ty: TypeRef| Field {
        name: name.to_string(),
        description: Some(description.to_string()),
        args: IndexMap::new(),
        ty,
        deprecation: None,
    };
    let mut ty = field(
        "__type",
        "A type in the GraphQL system",
        TypeRef::Named("__Type".to_string()),
    );
    let name = InputValue {
        name: "name".to_string(),
        description: None,
        ty: non_null("String"),
        default_value: None,
        default_literal: None,
        deprecation: None,
    };
    ty.args.insert(name.name.clone(), name);
    [
        field("__typename", "The name of this type", non_null("String")),
        field("__schema", "This GraphQL schema", non_null("__Schema")),
        ty,
    ]
}
