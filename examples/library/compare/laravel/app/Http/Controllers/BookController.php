<?php

namespace App\Http\Controllers;

use App\Http\Requests\NewBookRequest;
use App\Models\Book;
use Illuminate\Http\Request;

class BookController extends Controller
{
    public function index(Request $request)
    {
        $filter = $request->validate(['author' => ['required', 'string']]);

        return Book::where('author', $filter['author'])->orderBy('title')->simplePaginate(20);
    }

    public function show(Book $book)
    {
        return $book;
    }

    public function store(NewBookRequest $request)
    {
        return Book::create($request->validated());
    }
}
