import "@testing-library/jest-dom/vitest";

// jsdom has no canvas 2D context; null makes useCanvasLoop exit early.
HTMLCanvasElement.prototype.getContext = () => null;

// jsdom has no scrollIntoView.
Element.prototype.scrollIntoView = () => {};
